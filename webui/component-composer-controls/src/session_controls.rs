mod events;
mod poll;
use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{
    ActorId, ApprovalPolicy, CommandEnvelope, CommandId, Effort, HarnessCommand, SessionId,
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq)]
pub struct Controls {
    pub model_efforts: Signal<BTreeMap<String, Vec<Effort>>>,
    pub harness: Signal<String>,
    pub is_loaded: Signal<bool>,
    pub supported_policies: Signal<Vec<ApprovalPolicy>>,
    pub allowed_policies: Signal<Vec<ApprovalPolicy>>,
    pub policy: Signal<Option<ApprovalPolicy>>,
    pub effort: Signal<Option<Effort>>,
    pub is_steering_supported: Signal<bool>,
    pub active_turn: Signal<Option<gatehouse_wire::TurnId>>,
    pub is_plan_supported: Signal<bool>,
    pub is_plan: Signal<bool>,
    pub is_active: Signal<bool>,
    pub is_interrupt_allowed: Signal<bool>,
    pub pending: Signal<Option<(CommandId, HarnessCommand)>>,
    pub error: Signal<String>,
}

pub fn use_controls(client: Client, session: Option<SessionId>) -> Controls {
    let state = Controls {
        harness: use_signal(String::new),
        is_loaded: use_signal(|| false),
        model_efforts: use_signal(BTreeMap::new),
        supported_policies: use_signal(Vec::new),
        allowed_policies: use_signal(Vec::new),
        policy: use_signal(|| None),
        effort: use_signal(|| None),
        is_steering_supported: use_signal(|| false),
        active_turn: use_signal(|| None),
        is_plan_supported: use_signal(|| false),
        is_plan: use_signal(|| false),
        is_active: use_signal(|| false),
        is_interrupt_allowed: use_signal(|| false),
        pending: use_signal(|| None),
        error: use_signal(String::new),
    };
    let gate = use_context::<mochiba_webui_provider_workbench::polling::PollGate>();
    use_future(move || {
        let client = client.clone();
        let mut state = state;
        async move { poll::run(client, session, &mut state, gate).await }
    });
    state
}

pub fn send(
    client: Client,
    actor: ActorId,
    session: SessionId,
    command: HarnessCommand,
    mut state: Controls,
) {
    if state.pending.peek().is_some() {
        return;
    }
    let command_id = CommandId::new();
    state.pending.set(Some((command_id, command.clone())));
    state.error.set(String::new());
    spawn(async move {
        if let Err(error) = client
            .command(&CommandEnvelope {
                command_id,
                actor_id: actor,
                session_id: session,
                command,
            })
            .await
        {
            if state
                .pending
                .peek()
                .as_ref()
                .is_some_and(|(id, _)| *id == command_id)
            {
                state.pending.set(None);
            }
            state.error.set(error.to_string());
        }
    });
}
