use gatehouse_conversation::{
    AgentTarget, CheckpointPage, ChildOutputPage, ChildStatus, ChildTarget, Conversation,
    ConversationChild, DelegatedChild, DelegatedRun, DelegationPage, HistoryEntry, RestoredHistory,
    SwitchPreview, SwitchTransition, TransferPlan, TurnCheckpoint,
};
use gatehouse_goal::{GoalStatus, StartGoal, ThreadGoal};
use gatehouse_wire::{ApprovalPolicy, HarnessKind, SessionId};

use crate::data::common::{
    CLOCK_EPOCH_MS, CLOCK_EPOCH_SECS, SAMPLE_ACCOUNT_ID, actor_id, delegation_run_id,
    goal_request_id, profile_id, request_id, second_session_id, session_id, third_session_id,
    turn_id,
};

pub fn session_conversation(id: SessionId, harness: HarnessKind) -> Conversation {
    Conversation {
        id,
        owner_id: actor_id(),
        profile_id: profile_id(),
        machine_id: "worker-alpha".to_owned(),
        workspace: "/srv/workspaces/demo-api".to_owned(),
        active_session_id: id,
        children: vec![ConversationChild {
            session_id: id,
            target: AgentTarget {
                harness,
                acp_agent_id: None,
                account_id: Some(SAMPLE_ACCOUNT_ID.to_owned()),
                model: Some("claude-sonnet-4".to_owned()),
            },
            acknowledged_cursor: 1,
            last_event_sequence: 7,
            last_message_sequence: 1,
        }],
        history_cursor: 1,
        history_scope: None,
        transition: None,
        last_switch_error: None,
    }
}

pub fn session_checkpoints() -> CheckpointPage {
    session_checkpoints_at(6)
}

pub fn session_checkpoints_at(sequence: u64) -> CheckpointPage {
    let created = u64::try_from(CLOCK_EPOCH_MS)
        .unwrap_or(0)
        .saturating_sub(18_000);
    CheckpointPage {
        items: vec![TurnCheckpoint {
            session_id: session_id(),
            turn_id: turn_id(),
            sequence,
            created_at_unix_ms: created,
            has_workspace_changeset: true,
            prior: None,
        }],
        next: None,
    }
}

pub fn session_restored_history(populated: bool) -> Option<RestoredHistory> {
    if !populated {
        return None;
    }
    let created = u64::try_from(CLOCK_EPOCH_MS)
        .unwrap_or(0)
        .saturating_sub(90_000);
    Some(RestoredHistory {
        checkpoint: TurnCheckpoint {
            session_id: session_id(),
            turn_id: turn_id(),
            sequence: 6,
            created_at_unix_ms: created,
            has_workspace_changeset: true,
            prior: None,
        },
        items: vec![
            HistoryEntry {
                cursor: 1,
                session_id: session_id(),
                role: "user".to_owned(),
                text: "Draft the shared Transport trait for native and browser API clients."
                    .to_owned(),
            },
            HistoryEntry {
                cursor: 2,
                session_id: session_id(),
                role: "assistant".to_owned(),
                text: "Created `crates/apiclient` with `HttpTransport` and unit tests.".to_owned(),
            },
        ],
        next: None,
    })
}

pub fn session_delegations(populated: bool) -> DelegationPage {
    let items = if populated {
        vec![DelegatedRun {
            id: delegation_run_id(),
            source: session_id(),
            sequence: 6,
            prompt: "Verify preview bundle CSS and mobile layout".to_owned(),
            is_review: true,
            children: vec![
                DelegatedChild {
                    session_id: second_session_id(),
                    target: ChildTarget {
                        machine_id: Some("worker-alpha".to_owned()),
                        worker_template_id: None,
                        agent: Some(AgentTarget {
                            harness: HarnessKind::Codex,
                            acp_agent_id: None,
                            account_id: Some(SAMPLE_ACCOUNT_ID.to_owned()),
                            model: Some("claude-sonnet-4".to_owned()),
                        }),
                        workspace_path: Some("/srv/workspaces/demo-api".to_owned()),
                        workspace_id: None,
                    },
                    status: ChildStatus::Completed,
                    detail: Some("All layout assertions passed.".to_owned()),
                },
                DelegatedChild {
                    session_id: third_session_id(),
                    target: ChildTarget {
                        machine_id: Some("worker-beta".to_owned()),
                        worker_template_id: None,
                        agent: Some(AgentTarget {
                            harness: HarnessKind::Claude,
                            acp_agent_id: None,
                            account_id: Some(SAMPLE_ACCOUNT_ID.to_owned()),
                            model: Some("claude-opus-4".to_owned()),
                        }),
                        workspace_path: Some("/srv/workspaces/demo-api".to_owned()),
                        workspace_id: None,
                    },
                    status: ChildStatus::Completed,
                    detail: Some("Verified CSS breakpoints and focus order.".to_owned()),
                },
            ],
        }]
    } else {
        Vec::new()
    };
    DelegationPage { items, next: None }
}

pub fn delegation_child_output(label: &str) -> ChildOutputPage {
    ChildOutputPage {
        text: format!(
            "{label}: Checked desktop and mobile preview captures; no layout overlap detected."
        ),
        next: None,
    }
}

pub fn session_goal(populated: bool) -> Option<ThreadGoal> {
    if !populated {
        return None;
    }
    Some(ThreadGoal {
        session_id: session_id(),
        request: StartGoal {
            id: goal_request_id(),
            objective: "Complete browser API transport migration and capture UI previews"
                .to_owned(),
            condition: "All workspace unit tests, clippy checks, and preview shots pass".to_owned(),
            max_turns: 8,
            max_minutes: 45,
        },
        status: GoalStatus::Active,
        turns: 2,
        expires_at: CLOCK_EPOCH_SECS + 1_800,
        detail: Some("Transport migration merged; running preview verification.".to_owned()),
    })
}

pub fn paused_session_goal() -> Option<ThreadGoal> {
    let mut goal = session_goal(true)?;
    goal.status = GoalStatus::Paused;
    goal.detail = Some("Paused while operator reviews diff.".to_owned());
    Some(goal)
}

pub fn multi_child_conversation() -> Conversation {
    let mut conv = session_conversation(session_id(), HarnessKind::Claude);
    conv.children.insert(
        0,
        ConversationChild {
            session_id: second_session_id(),
            target: AgentTarget {
                harness: HarnessKind::Codex,
                acp_agent_id: None,
                account_id: Some(SAMPLE_ACCOUNT_ID.to_owned()),
                model: Some("claude-sonnet-4".to_owned()),
            },
            acknowledged_cursor: 1,
            last_event_sequence: 4,
            last_message_sequence: 1,
        },
    );
    conv
}

pub fn transitioning_conversation() -> Conversation {
    let mut conv = session_conversation(session_id(), HarnessKind::Claude);
    conv.transition = Some(SwitchTransition {
        coordinator_id: request_id(),
        id: delegation_run_id(),
        source: session_id(),
        destination: second_session_id(),
        phase: "recovery_required".to_owned(),
        failure: Some("Target orchestrator timed out during context handoff.".to_owned()),
    });
    conv.last_switch_error = Some("Previous agent handoff timed out on worker-alpha.".to_owned());
    conv
}

pub fn switch_preview() -> SwitchPreview {
    SwitchPreview {
        active_approval_policy: ApprovalPolicy::OnRequest,
        effective_approval_policy: ApprovalPolicy::Never,
        source_event_sequence: 7,
        preview_id: "preview-switch-01".to_owned(),
        conversation_id: session_id(),
        active_session_id: session_id(),
        retained_session_id: None,
        target: AgentTarget {
            harness: HarnessKind::Claude,
            acp_agent_id: None,
            account_id: Some(SAMPLE_ACCOUNT_ID.to_owned()),
            model: Some("claude-opus-4".to_owned()),
        },
        transfer: TransferPlan {
            through_cursor: 2,
            included_entries: 2,
            omitted_entries: 1,
            estimated_input_tokens: 1_450,
            estimate_method: "character_heuristic".to_owned(),
            archive_path: ".mochiba/handoff-01.md".to_owned(),
            context: "User: Move HTTP fetch calls behind Transport.\nAssistant: Extracted ApiClient and mounted ApiProvider.".to_owned(),
        },
        cost_notice: "Transferred context is billed as new input tokens on the target model."
            .to_owned(),
    }
}
