use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_webui_model::EventTimeline;
use gatehouse_wire::{ActorId, HarnessEvent, SessionId};

use crate::delta::MessageStore;
use crate::dom::scroll_to_bottom;
use crate::driver::run_transcript_stream;
use crate::event_view::Event;
use crate::turn_view;
use crate::window::{use_derived_transcript, use_virtual_window};

#[component]
#[allow(clippy::too_many_lines)]
pub fn Transcript(
    client: Client,
    actor: ActorId,
    session: SessionId,
    harness: Option<gatehouse_wire::HarnessKind>,
    oncompleted: Option<EventHandler<u64>>,
) -> Element {
    let mut requests = use_context::<Signal<mochiba_webui_component_requests::Requests>>();
    let timeline = use_signal(move || EventTimeline::new(session));
    let messages = use_signal(MessageStore::new);
    let error = use_signal(String::new);
    let startup_failure = use_signal(|| None::<String>);

    let derived = use_derived_transcript(timeline, messages);
    let window = use_virtual_window(session, timeline, derived);
    let mut is_following = window.is_following;
    let mut has_unread_below = window.has_unread_below;
    let mut expanded_earlier = window.expanded_earlier;

    use_effect(move || {
        let _ = timeline.read().after();
        let _ = messages.read().len();
        // Re-run after the virtualized DOM slice commits its spacer and tail turns.
        let _ = window.range.read();
        if is_following() {
            scroll_to_bottom(session);
        }
    });

    let gate = use_context::<mochiba_webui_provider_workbench::polling::PollGate>();
    let stream_client = client.clone();
    use_future(move || {
        run_transcript_stream(
            stream_client.clone(),
            gate,
            session,
            timeline,
            messages,
            error,
            startup_failure,
        )
    });

    use_effect(move || {
        requests.write().sessions.insert(
            session,
            mochiba_webui_component_requests::pending(timeline.read().events()),
        );
    });
    crate::voice_reply::use_publish_outcome(session, timeline, messages);

    let latest_completion = use_memo(move || {
        timeline.read().events().iter().rev().find_map(|e| {
            matches!(e.event, HarnessEvent::TurnCompleted { .. }).then_some(e.sequence)
        })
    });
    use_effect(move || {
        if let Some(notify) = oncompleted
            && let Some(sequence) = latest_completion()
        {
            notify.call(sequence);
        }
    });
    let diff_queue =
        crate::turn_changes::use_turn_diff_queue(client.clone(), session, latest_completion);
    let snapshot = derived.read();
    let total_turns = snapshot.turns.len();
    let range = window.clamped_range(total_turns);
    let is_starting =
        !snapshot.has_events && startup_failure().is_none() && !snapshot.is_any_rejected_message;
    let mut scroll_window = window.clone();
    let mut earlier_window = window;
    rsx! {
        div {
            id: "transcript-{session}",
            class: "transcript",
            role: "log",
            aria_label: "Agent conversation",
            onscroll: move |event| {
                scroll_window.on_scroll(
                    derived.peek().turns.len(),
                    event.scroll_top(),
                    f64::from(event.client_height()),
                    f64::from(event.scroll_height()),
                );
            },
            mochiba_webui_component_session_tools::checkpoints::History { client: client.clone(), session }
            if is_starting { p { class: "empty-small", "Starting the agent…" } }
            if let Some(reason) = startup_failure() { p { class: "error", role: "alert", "{reason}" } }
            if let Some(status) = snapshot.status {
                p { class: if status == "Ready" && total_turns > 0 { "visually-hidden" } else { "status-line" }, role: "status", "{status}" }
            }
            if range.top_spacer_px > 0.0 {
                div { class: "transcript-spacer", aria_hidden: "true", style: "height:{range.top_spacer_px:.1}px" }
            }
            if range.hidden_before > 0 {
                button {
                    r#type: "button",
                    class: "transcript-load-earlier",
                    onclick: move |_| {
                        earlier_window.load_earlier(session);
                    },
                    "Load earlier turns ({range.hidden_before} hidden)"
                }
            }
            for (offset, turn) in snapshot.turns[range.start..range.end].iter().enumerate() {
                turn_view::ConversationTurn {
                    key: "{turn.id}",
                    client: client.clone(),
                    actor,
                    session,
                    harness,
                    is_plan: snapshot.planning_turns.contains(&turn.id),
                    turn_index: range.start + offset,
                    turn: turn.clone(),
                    diff_queue,
                }
            }
            if range.bottom_spacer_px > 0.0 {
                div { class: "transcript-spacer", aria_hidden: "true", style: "height:{range.bottom_spacer_px:.1}px" }
            }
            for envelope in &snapshot.ungrouped {
                Event { key: "standalone-{envelope.sequence}", event: envelope.event.clone(), client: client.clone(), actor, session }
            }
            if !is_following() && has_unread_below() {
                button {
                    r#type: "button",
                    class: "transcript-jump-latest",
                    onclick: move |_| {
                        is_following.set(true);
                        has_unread_below.set(false);
                        expanded_earlier.set(0);
                        scroll_to_bottom(session);
                    },
                    "Jump to latest"
                }
            }
            if !error().is_empty() { p { class: "error", role: "alert", "{error}" } }
        }
    }
}
