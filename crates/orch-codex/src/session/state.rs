use std::collections::BTreeMap;

use gatehouse_wire::{RequestId, TurnId};
use orch_codex_wire::{InteractionKind, RpcId, TurnResponse};
use orch_driver::DriverError;

use crate::version::harness;

const MAX_PENDING_INTERACTIONS: usize = 128;
const MAX_TRACKED_TURNS: usize = 10_000;

#[derive(Debug, Clone)]
pub(super) struct PendingInteraction {
    pub provider_id: RpcId,
    pub kind: InteractionKind,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum PendingRequest {
    TurnStart { turn_id: TurnId },
    Interrupt,
    Steer { turn_id: TurnId },
}

pub(super) struct SessionState {
    next_request_id: i64,
    pub(super) controls: super::ControlState,
    provider_turns: BTreeMap<String, TurnId>,
    active_gatehouse_turn: Option<TurnId>,
    active_provider_turn: Option<String>,
    pending_requests: BTreeMap<RpcId, PendingRequest>,
    pending_interactions: BTreeMap<RequestId, PendingInteraction>,
    turns_started: u32,
    max_turns: Option<u32>,
    is_disconnect_emitted: bool,
}

impl SessionState {
    pub(super) fn new(max_turns: Option<u32>, controls: super::ControlState) -> Self {
        Self {
            next_request_id: 4,
            controls,
            provider_turns: BTreeMap::new(),
            active_gatehouse_turn: None,
            active_provider_turn: None,
            pending_requests: BTreeMap::new(),
            pending_interactions: BTreeMap::new(),
            turns_started: 0,
            max_turns,
            is_disconnect_emitted: false,
        }
    }

    pub(super) fn start_turn(&mut self, turn_id: TurnId) -> Result<RpcId, DriverError> {
        if self.active_gatehouse_turn.is_some() {
            return Err(DriverError::protocol(harness(), "a turn is already active"));
        }
        if self
            .max_turns
            .is_some_and(|maximum| self.turns_started >= maximum)
        {
            return Err(DriverError::protocol(
                harness(),
                "the configured turn limit was reached",
            ));
        }
        let request_id = self.next_request_id()?;
        self.pending_requests
            .insert(request_id.clone(), PendingRequest::TurnStart { turn_id });
        self.active_gatehouse_turn = Some(turn_id);
        self.turns_started += 1;
        Ok(request_id)
    }

    pub(super) fn rollback_turn(&mut self, request_id: &RpcId) {
        if self.pending_requests.remove(request_id).is_some() {
            self.active_gatehouse_turn = None;
            self.active_provider_turn = None;
            self.turns_started = self.turns_started.saturating_sub(1);
        }
    }

    pub(super) fn interrupt(&mut self) -> Result<(RpcId, String), DriverError> {
        if self
            .pending_requests
            .values()
            .any(|request| matches!(request, PendingRequest::Interrupt))
        {
            return Err(DriverError::protocol(
                harness(),
                "an interrupt request is already pending",
            ));
        }
        let provider_id = self
            .active_provider_turn
            .clone()
            .ok_or_else(|| DriverError::protocol(harness(), "no acknowledged turn is active"))?;
        let request_id = self.next_request_id()?;
        self.pending_requests
            .insert(request_id.clone(), PendingRequest::Interrupt);
        Ok((request_id, provider_id))
    }

    pub(super) fn steer(&mut self, turn_id: TurnId) -> Result<(RpcId, String), DriverError> {
        if self.active_gatehouse_turn != Some(turn_id)
            || self.pending_requests.len() >= MAX_PENDING_INTERACTIONS
        {
            return Err(DriverError::protocol(
                harness(),
                "active turn changed or too many pending requests",
            ));
        }
        let provider = self
            .active_provider_turn
            .clone()
            .ok_or_else(|| DriverError::protocol(harness(), "turn has not been acknowledged"))?;
        let id = self.next_request_id()?;
        self.pending_requests
            .insert(id.clone(), PendingRequest::Steer { turn_id });
        Ok((id, provider))
    }

    pub(super) fn is_matching_turn(&self, provider: &str, turn: TurnId) -> bool {
        self.provider_turns.get(provider) == Some(&turn)
    }
    pub(super) fn is_turn_active(&self) -> bool {
        self.active_gatehouse_turn.is_some()
    }

    pub(super) fn active_provider_turn(&self) -> Option<String> {
        self.active_provider_turn.clone()
    }

    pub(super) fn take_request(&mut self, id: &RpcId) -> Option<PendingRequest> {
        self.pending_requests.remove(id)
    }

    pub(super) fn discard_request(&mut self, id: &RpcId) {
        self.pending_requests.remove(id);
    }

    pub(super) fn correlate_turn(&mut self, provider_id: &str) -> Result<TurnId, DriverError> {
        if let Some(turn_id) = self.provider_turns.get(provider_id) {
            if self
                .active_gatehouse_turn
                .is_some_and(|active| active != *turn_id)
            {
                return Err(DriverError::protocol(
                    harness(),
                    "provider reused a turn id for a different turn",
                ));
            }
            return Ok(*turn_id);
        }
        let turn_id = self.active_gatehouse_turn.ok_or_else(|| {
            DriverError::protocol(harness(), "received an event for an unknown turn")
        })?;
        if self
            .active_provider_turn
            .as_deref()
            .is_some_and(|active| active != provider_id)
        {
            return Err(DriverError::protocol(
                harness(),
                "received conflicting active turn identifiers",
            ));
        }
        if self.provider_turns.len() >= MAX_TRACKED_TURNS {
            return Err(DriverError::protocol(
                harness(),
                "too many provider turns were observed",
            ));
        }
        self.active_provider_turn = Some(provider_id.to_owned());
        self.provider_turns.insert(provider_id.to_owned(), turn_id);
        Ok(turn_id)
    }

    pub(super) fn accept_turn_response(
        &mut self,
        request: PendingRequest,
        response: &TurnResponse,
    ) -> Result<(), DriverError> {
        if self.pending_interactions.len() >= MAX_PENDING_INTERACTIONS {
            return Err(DriverError::protocol(
                harness(),
                "too many server requests are pending",
            ));
        }
        let PendingRequest::TurnStart { turn_id } = request else {
            return Err(DriverError::protocol(
                harness(),
                "interrupt response contained a turn",
            ));
        };
        let observed = self.correlate_turn(&response.turn.id)?;
        if observed != turn_id {
            return Err(DriverError::protocol(
                harness(),
                "turn response did not match the originating command",
            ));
        }
        Ok(())
    }

    pub(super) fn fail_request(&mut self, request: PendingRequest) {
        if matches!(request, PendingRequest::TurnStart { .. }) {
            self.turns_started = self.turns_started.saturating_sub(1);
            self.active_gatehouse_turn = None;
            self.active_provider_turn = None;
        }
    }

    pub(super) fn complete_turn(&mut self, provider_id: &str) -> Result<TurnId, DriverError> {
        let turn_id = self.correlate_turn(provider_id)?;
        if self.active_provider_turn.as_deref() == Some(provider_id) {
            self.active_gatehouse_turn = None;
            self.active_provider_turn = None;
        }
        Ok(turn_id)
    }

    pub(super) fn add_interaction(
        &mut self,
        request_id: RequestId,
        interaction: PendingInteraction,
    ) -> Result<(), DriverError> {
        if self
            .pending_interactions
            .values()
            .any(|pending| pending.provider_id == interaction.provider_id)
        {
            return Err(DriverError::protocol(
                harness(),
                "received a duplicate server request id",
            ));
        }
        self.pending_interactions.insert(request_id, interaction);
        Ok(())
    }

    pub(super) fn interaction(&self, request_id: RequestId) -> Option<PendingInteraction> {
        self.pending_interactions.get(&request_id).cloned()
    }

    pub(super) fn remove_interaction(&mut self, request_id: RequestId) {
        self.pending_interactions.remove(&request_id);
    }

    pub(super) fn resolve_provider_interaction(&mut self, provider_id: &RpcId) {
        self.pending_interactions
            .retain(|_, pending| &pending.provider_id != provider_id);
    }

    pub(super) fn mark_disconnected(&mut self) -> bool {
        if self.is_disconnect_emitted {
            false
        } else {
            self.is_disconnect_emitted = true;
            true
        }
    }

    fn next_request_id(&mut self) -> Result<RpcId, DriverError> {
        let value = self.next_request_id;
        self.next_request_id = value
            .checked_add(1)
            .ok_or_else(|| DriverError::protocol(harness(), "request id space was exhausted"))?;
        Ok(RpcId::Integer(value))
    }
}
