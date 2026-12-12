use dioxus::prelude::*;
use gatehouse_webui_api::{ApiError, Client};
use gatehouse_wire::{RequestId, SessionId};

use crate::driver::{TerminalSignals, run_terminal_stream};
use crate::selection::{
    SelectionListener, focus_composer, format_terminal_selection, screen_selection,
};

#[component]
pub(crate) fn Terminal(
    client: Client,
    session: SessionId,
    terminal_id: RequestId,
    tab_number: usize,
    number: usize,
    total_panes: usize,
    is_restored: bool,
    is_live_stream_allowed: bool,
    oncontext: EventHandler<String>,
) -> Element {
    let id = use_signal(|| terminal_id);
    let mut content = use_signal(Vec::<Vec<crate::screen::Span>>::new);
    let has_output_gap = use_signal(|| false);
    let mut status = use_signal(|| "Connecting…".to_string());
    let connected = use_signal(|| false);
    let mut retry = use_signal(|| false);
    let mut can_retry = use_signal(|| false);
    let mut pending = use_signal(std::collections::VecDeque::<Vec<u8>>::new);
    let mut live_stream = use_signal(|| is_live_stream_allowed);
    let mut has_selection = use_signal(|| false);
    let parser =
        use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(vt100::Parser::new(14, 80, 5000))));
    let mut input_ready = use_waker::<()>();

    use_effect(use_reactive!(|(is_live_stream_allowed)| {
        if *live_stream.peek() != is_live_stream_allowed {
            live_stream.set(is_live_stream_allowed);
            input_ready.wake(());
        }
    }));

    // Synchronize the Ask about selection button whenever the DOM selection changes anywhere.
    let _selection_listener = use_hook(move || {
        std::rc::Rc::new(SelectionListener::new(move || {
            let active = screen_selection(terminal_id).is_some();
            if *has_selection.peek() != active {
                has_selection.set(active);
            }
        }))
    });

    let enqueue = EventHandler::new(move |bytes| {
        if pending.peek().len() < 128 {
            pending.write().push_back(bytes);
            input_ready.wake(());
        } else {
            status.set("Input queue is full. Wait before typing more.".into());
        }
    });
    let stream_parser = parser.clone();
    let stream_client = client.clone();
    use_future(move || {
        run_terminal_stream(
            stream_client.clone(),
            session,
            id(),
            is_restored,
            stream_parser.clone(),
            input_ready,
            TerminalSignals {
                content,
                has_output_gap,
                status,
                connected,
                retry,
                can_retry,
                pending,
                live_stream,
            },
        )
    });

    let older = parser.clone();
    rsx! { section { class: "terminal-panel", aria_label: "Workspace terminal",
        onfocusin: move |_| input_ready.wake(()),
        div { class: "terminal-toolbar",
            strong { "{number}" }
            span { role: "status", "{status}" }
            button {
                r#type: "button",
                class: "terminal-ask-selection",
                disabled: !has_selection(),
                title: "Send selected terminal output to composer (Ctrl/⌘+Shift+L)",
                onmousedown: move |event| event.prevent_default(),
                onclick: move |_| {
                    if let Some(raw) = screen_selection(id())
                        && let Some(snippet) =
                            format_terminal_selection(tab_number, number, total_panes, &raw)
                    {
                        oncontext.call(snippet);
                        focus_composer();
                    }
                },
                "Ask about selection"
            }
            button { disabled: !connected(), onclick: move |_| enqueue.call(vec![3]), "Ctrl+C" }
            button { aria_label: "Earlier terminal output", title: "Scroll back one page", onclick: move |_| {
                let mut p = older.borrow_mut();
                let offset = p.screen().scrollback() + usize::from(p.screen().size().0);
                p.screen_mut().set_scrollback(offset);
                content.set(crate::screen::render(p.screen()));
            }, "Earlier" }
            button { aria_label: "Latest terminal output", onclick: move |_| {
                let mut p = parser.borrow_mut();
                p.screen_mut().set_scrollback(0);
                content.set(crate::screen::render(p.screen()));
            }, "Latest" }
            if can_retry() {
                button { onclick: move |_| { retry.set(true); can_retry.set(false); }, "Reconnect" }
            }
        }
        if has_output_gap() {
            p { class: "terminal-history-gap", role: "status", "Earlier terminal output is no longer available." }
        }
        crate::keyboard::KeyboardScreen {
            terminal_id: id(),
            tab_number,
            pane_number: number,
            total_panes,
            is_connected: connected(),
            rows: content(),
            onbytes: enqueue,
            onerror: move |error| status.set(error),
            oncontext,
        }
    } }
}
pub(crate) const UNSUPPORTED_STATUS: &str = "Terminal unavailable on this runtime";

/// Map a terminal API error to its status text and whether retrying makes sense.
pub(crate) fn terminal_error_state(error: ApiError, is_input_uncertain: bool) -> (String, bool) {
    if matches!(error, ApiError::Unsupported) {
        return (UNSUPPORTED_STATUS.to_owned(), false);
    }
    let message = if is_input_uncertain {
        format!("{error} Check the terminal before sending the command again.")
    } else {
        error.to_string()
    };
    (message, true)
}
