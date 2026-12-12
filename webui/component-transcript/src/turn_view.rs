use crate::presentation::{Block, blocks};
use crate::tool_groups::{DisplayBlock, group_blocks};
use crate::tool_view::{ToolGroupView, ToolItem};
use crate::turns::Turn;
use crate::{Event, ProposedPlan, UserMessage};
use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, HarnessEvent, HarnessKind, SessionId};
use mochiba_webui_component_icons::{Glyph, Icon};

pub(crate) fn message_time(milliseconds: u64) -> String {
    if milliseconds > 8_640_000_000_000_000 {
        return String::new();
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "Valid ECMAScript timestamps fit in 53 bits"
    )]
    let time = js_sys::Date::new(&(milliseconds as f64).into());
    format!("{:02}:{:02}", time.get_hours(), time.get_minutes())
}

#[component]
pub(crate) fn ConversationTurn(
    client: Client,
    actor: ActorId,
    session: SessionId,
    harness: Option<HarnessKind>,
    is_plan: bool,
    turn_index: usize,
    turn: Turn,
    diff_queue: crate::turn_changes::TurnDiffQueue,
) -> Element {
    let turn_id = turn.id;
    let completion = turn.events.iter().find_map(|event| match &event.event {
        HarnessEvent::TurnCompleted { is_success, .. } => Some((event.sequence, *is_success)),
        _ => None,
    });
    let author = match harness {
        Some(HarnessKind::Acp) => "ACP",
        Some(HarnessKind::Antigravity) => "Antigravity",
        Some(HarnessKind::Claude) => "Claude",
        Some(HarnessKind::Codex) => "Codex",
        Some(HarnessKind::OpenCode) => "OpenCode",
        None => "Agent",
    };
    let mut reasoning = Vec::new();
    let mut recap = None;
    let visible = blocks(&turn.events, is_plan)
        .into_iter()
        .filter_map(|block| match block {
            Block::Reasoning(text) if completion.is_some() => {
                reasoning.push(text);
                None
            }
            Block::Event(HarnessEvent::TurnCompleted { summary, .. }) => {
                recap = summary;
                None
            }
            block => Some(block),
        })
        .collect::<Vec<_>>();
    let has_reply = visible
        .iter()
        .any(|block| matches!(block, Block::Text(_) | Block::Plan(_)));
    let fallback = (!has_reply).then(|| recap.take()).flatten();
    let copy_text = completion.and_then(|_| {
        let reply = visible
            .iter()
            .filter_map(|block| match block {
                Block::Text(text) | Block::Plan(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        (!reply.trim().is_empty()).then_some(reply)
    });
    let display_blocks = group_blocks(visible);

    rsx! {
        section {
            class: "conversation-turn",
            "data-turn-index": "{turn_index}",
            for (index, message) in turn.inputs.into_iter().enumerate() {
                UserMessage { key: "{message.command_id}", message: message.clone(), session, is_delivered: index == 0 && !turn.events.is_empty() }
            }
            if has_reply || fallback.is_some() {
                div { class: "reply-author", Icon { kind: Glyph::Brand } "{author}" }
            }
            for (index, block) in display_blocks.into_iter().enumerate() {
                match block {
                    DisplayBlock::Text(text) => rsx! { article { key: "text-{index}", class: "agent-message", aria_label: "{author} reply", mochiba_webui_component_ui::Markdown { text } } },
                    DisplayBlock::Plan(text) => rsx! { ProposedPlan { key: "plan-{index}", text } },
                    DisplayBlock::Reasoning(text) => rsx! { details { key: "reason-{index}", class: "reasoning", summary { "Thinking" } pre { class: "prose", "{text}" } } },
                    DisplayBlock::Tool(tool) => rsx! { ToolItem { key: "tool-{tool.id}-{index}", tool } },
                    DisplayBlock::ToolGroup(group) => rsx! { ToolGroupView { key: "tool-group-{index}", group } },
                    DisplayBlock::Event(event) => rsx! { Event { key: "event-{index}", event, client: client.clone(), actor, session } },
                }
            }
            if let Some(text) = fallback { article { class: "agent-message", mochiba_webui_component_ui::Markdown { text } } }
            if let Some((sequence, is_success)) = completion {
                {
                    let checkpoints = diff_queue.checkpoints.read();
                    let has_workspace_changeset = checkpoints
                        .get(&sequence)
                        .is_some_and(|cp| cp.has_workspace_changeset);
                    let is_auto_queued =
                        crate::turn_changes::is_within_auto_fetch_window(&checkpoints, sequence);
                    let state = diff_queue.diff_cache.read().get(&sequence).cloned();
                    let is_forbidden = diff_queue.changes_forbidden.cloned();
                    rsx! {
                        crate::turn_changes::TurnChangesCard {
                            session,
                            sequence,
                            has_workspace_changeset,
                            state,
                            is_forbidden,
                            is_auto_queued,
                            onrequestload: move |seq| diff_queue.request_load(seq),
                        }
                    }
                }
                div { class: "turn-footer",
                    if let Some(text) = copy_text { crate::copy::CopyReply { text } }
                    details { class: "turn-summary", open: !is_success,
                        summary { if is_success { Icon { kind: Glyph::Check } "Turn complete" } else { "Turn failed" } Icon { kind: Glyph::Chevron } }
                        if let Some(text) = recap { pre { class: "prose", "{text}" } }
                        for (index, text) in reasoning.into_iter().enumerate() { details { key: "thought-{index}", class: "reasoning", summary { "Thinking" } pre { class: "prose", "{text}" } } }
                        mochiba_webui_component_session_tools::checkpoints::RestoreTurn { client, session, turn: turn_id, sequence }
                    }
                }
            }
        }
    }
}
