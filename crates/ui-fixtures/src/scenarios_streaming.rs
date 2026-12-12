//! SSE mock routes for authenticated scenarios and a virtualized long-transcript scenario.

use gatehouse_wire::{
    CommandId, EventEnvelope, HarnessEvent, MessagePage, SessionId, TurnId, UserMessage,
};
use serde_json::json;

use crate::data::{CLOCK_EPOCH_MS, SAMPLE_SESSION_ID, egress_traffic_events, terminal_output};
use crate::scenarios::{populated, second_session_path, session_path};
use crate::scenarios_variants::replace_route;
use crate::schema::{Route, Scenario, SseEvent, SseRoute};

/// Idle and terminal SSE stubs attached to every authenticated populated scenario.
pub(crate) fn authenticated_sse_routes() -> Result<Vec<SseRoute>, serde_json::Error> {
    let output = terminal_output();
    let mut terminal_events = Vec::new();
    for chunk in output.chunks {
        terminal_events.push(SseEvent {
            event: Some("terminal_output".to_owned()),
            id: Some(chunk.sequence.to_string()),
            data: serde_json::to_value(chunk)?,
        });
    }
    terminal_events.push(SseEvent {
        event: Some("terminal_state".to_owned()),
        id: Some(output.next.to_string()),
        data: json!({
            "is_running": output.is_running,
            "is_closed": output.is_closed,
            "next": output.next,
            "history_lost": output.history_lost,
        }),
    });

    let traffic_sse_events: Vec<SseEvent> = egress_traffic_events()
        .into_iter()
        .map(|ev| {
            let id = ev.event_id.clone();
            Ok(SseEvent {
                event: Some("egress_traffic".to_owned()),
                id: Some(id),
                data: serde_json::to_value(ev)?,
            })
        })
        .collect::<Result<Vec<_>, serde_json::Error>>()?;

    Ok(vec![
        SseRoute {
            path: "/api/v1/sessions/stream".to_owned(),
            events: Vec::new(),
        },
        SseRoute {
            path: session_path("/stream"),
            events: Vec::new(),
        },
        SseRoute {
            path: session_path("/network/stream"),
            events: traffic_sse_events.clone(),
        },
        SseRoute {
            path: "/api/v1/network/traffic/stream".to_owned(),
            events: traffic_sse_events,
        },
        SseRoute {
            path: second_session_path("/stream"),
            events: Vec::new(),
        },
        SseRoute {
            path: session_path("/terminals/*/stream"),
            events: terminal_events,
        },
        SseRoute {
            path: second_session_path("/terminals/*/stream"),
            events: Vec::new(),
        },
    ])
}

/// Idle catalog SSE stub for the signed-in `empty` scenario.
pub(crate) fn empty_sse_routes() -> Vec<SseRoute> {
    vec![SseRoute {
        path: "/api/v1/sessions/stream".to_owned(),
        events: Vec::new(),
    }]
}

/// Long 36-turn session showcasing transcript virtualization and collapsed tool groups.
pub(crate) fn session_virtualized_scenario() -> Result<Scenario, serde_json::Error> {
    let mut base = populated()?;
    "Long 36-turn session exercising transcript virtualization and collapsed consecutive tool calls"
        .clone_into(&mut base.description);

    let session_id: SessionId = SAMPLE_SESSION_ID.parse().expect("static session id");
    let turn_count: u64 = 36;
    let base_ts = u64::try_from(CLOCK_EPOCH_MS).expect("positive clock epoch");
    let mut messages = Vec::with_capacity(usize::try_from(turn_count).expect("fits usize"));
    let mut events = Vec::new();
    let mut seq = 0_u64;

    for idx in 1..=turn_count {
        let cmd_id: CommandId = format!("01960000-0000-7000-8000-00000001{idx:04x}")
            .parse()
            .expect("deterministic command id");
        let turn_id: TurnId = format!("01960000-0000-7000-8000-00000002{idx:04x}")
            .parse()
            .expect("deterministic turn id");
        let ts = base_ts + idx * 1_000;

        messages.push(UserMessage {
            sequence: idx,
            command_id: cmd_id,
            turn_id,
            text: format!("Step {idx}: verify streaming cursor invariants and check output."),
            images: Vec::new(),
            attachments: Vec::new(),
            submitted_at_unix_ms: ts,
            delivery_status: "accepted".to_owned(),
            rejection_reason: None,
        });

        if idx == turn_count {
            for tool_num in 1..=3 {
                seq += 1;
                events.push(EventEnvelope {
                    session_id,
                    sequence: seq,
                    emitted_at_unix_ms: ts + tool_num * 10,
                    event: HarnessEvent::ToolStarted {
                        turn_id,
                        tool_id: format!("tool-batch-{tool_num}"),
                        name: format!("Check step {tool_num}"),
                        summary: Some(format!("crate-{tool_num}")),
                    },
                });
                seq += 1;
                events.push(EventEnvelope {
                    session_id,
                    sequence: seq,
                    emitted_at_unix_ms: ts + tool_num * 10 + 5,
                    event: HarnessEvent::ToolCompleted {
                        turn_id,
                        tool_id: format!("tool-batch-{tool_num}"),
                        is_success: true,
                        output: Some(format!("step {tool_num} passed")),
                    },
                });
            }
        }

        seq += 1;
        events.push(EventEnvelope {
            session_id,
            sequence: seq,
            emitted_at_unix_ms: ts + 100,
            event: HarnessEvent::TextDelta {
                turn_id,
                text: format!("Completed verification pass {idx} with zero sequence gaps."),
            },
        });
        seq += 1;
        events.push(EventEnvelope {
            session_id,
            sequence: seq,
            emitted_at_unix_ms: ts + 150,
            event: HarnessEvent::TurnCompleted {
                turn_id,
                is_success: true,
                summary: None,
            },
        });
    }

    replace_route(
        &mut base.routes,
        Route::get_ok(
            session_path("/messages"),
            &MessagePage {
                items: messages,
                next: None,
            },
        )?,
    );
    replace_route(
        &mut base.routes,
        Route::get_ok(session_path("/events"), &events)?,
    );
    Ok(base)
}
