use super::Controls;
use dioxus::prelude::*;
use gatehouse_webui_api::{ApiError, Client, Profile};
use gatehouse_wire::{CommandDelivery, SessionAction, SessionId};
use mochiba_webui_provider_workbench::polling::PollGate;

pub(super) async fn run(
    client: Client,
    session: Option<SessionId>,
    state: &mut Controls,
    gate: PollGate,
) {
    let Some(id) = session else {
        return;
    };
    let mut initialized = false;
    let mut after = 0;
    let mut replay_target = 0;
    loop {
        gate.wait(Some(id)).await;
        if !initialized {
            match initialize(&client, id, state).await {
                Ok(sequence) => {
                    replay_target = sequence;
                    initialized = true;
                    state.error.set(String::new());
                }
                Err(error) => {
                    state.error.set(error.to_string());
                    gate.failed(Some(id), error);
                }
            }
        }
        if initialized {
            match client.events(id, after).await {
                Ok(events) => {
                    for envelope in events {
                        after = after.max(envelope.sequence);
                        super::events::apply(*state, envelope.event);
                    }
                    state.is_loaded.set(after >= replay_target);
                }
                Err(error) => {
                    state.error.set(error.to_string());
                    gate.failed(Some(id), error);
                }
            }
            let pending = state.pending.peek().clone();
            if let Some((command, _)) = pending {
                match client
                    .get::<CommandDelivery>(&format!("/api/v1/sessions/{id}/commands/{command}"))
                    .await
                {
                    Ok(CommandDelivery::Rejected { message }) => {
                        if state
                            .pending
                            .peek()
                            .as_ref()
                            .is_some_and(|(id, _)| *id == command)
                        {
                            state.pending.set(None);
                            state.error.set(message);
                        }
                    }
                    Err(error) => gate.command_failed(id, error),
                    _ => {}
                }
            }
        }
        gloo_timers::future::TimeoutFuture::new(750).await;
    }
}

async fn initialize(client: &Client, id: SessionId, state: &mut Controls) -> Result<u64, ApiError> {
    let record = client.session(id).await?;
    let request = record.value.start.request;
    state.harness.set(request.harness.to_string());
    state.policy.set(Some(request.options.approval_policy));
    state.is_active.set(matches!(
        record.value.status.as_str(),
        "running" | "waiting_for_approval" | "stopping"
    ));
    let mut granted = request.options.allowed_approval_policies;
    granted.insert(request.options.approval_policy);
    let profile = client
        .catalog_all::<Profile>("profiles")
        .await?
        .into_iter()
        .find(|record| record.value.id == request.profile_id)
        .ok_or(ApiError::Forbidden)?
        .value;
    if !profile.enabled {
        return Err(ApiError::Forbidden);
    }
    state.is_interrupt_allowed.set(
        request.allowed_actions.contains(&SessionAction::Interrupt)
            && profile.allowed_actions.contains(&SessionAction::Interrupt),
    );
    state.allowed_policies.set(
        profile
            .approval_policies
            .into_iter()
            .filter(|policy| granted.contains(policy))
            .collect(),
    );
    Ok(record.value.last_sequence)
}
