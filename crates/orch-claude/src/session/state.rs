use std::collections::{BTreeMap, BTreeSet, VecDeque};

use gatehouse_wire::{ProviderSessionId, RequestId, TurnId};
use orch_driver::DriverError;
use orch_jsonl::LineDecoder;
use serde_json::Value;

const MAX_PENDING_APPROVALS: usize = 128;
const MAX_PENDING_TURNS: usize = 128;

pub(super) struct ReaderState {
    pub decoder: LineDecoder,
    pub events: VecDeque<gatehouse_wire::HarnessEvent>,
    pub is_finished: bool,
    pub is_disconnect_emitted: bool,
}

impl ReaderState {
    pub fn new(max_line_bytes: usize) -> Result<Self, DriverError> {
        let decoder = LineDecoder::new(max_line_bytes).map_err(|error| {
            DriverError::protocol(
                gatehouse_wire::HarnessKind::Claude,
                format!("could not initialize JSONL decoder: {error}"),
            )
        })?;
        Ok(Self {
            decoder,
            events: VecDeque::new(),
            is_finished: false,
            is_disconnect_emitted: false,
        })
    }
}

#[derive(Clone)]
pub(super) struct PendingApproval {
    pub provider_request_id: String,
    pub tool_use_id: String,
    pub input: Value,
}

pub(super) enum PendingInsert {
    Added(RequestId),
    Duplicate,
    Full,
}

#[derive(Default)]
pub(super) struct SessionState {
    provider_session_id: Option<ProviderSessionId>,
    capabilities: BTreeSet<String>,
    pub is_plan: bool,
    turns: VecDeque<TurnId>,
    turn_uuids: BTreeMap<String, TurnId>,
    partial_text: BTreeSet<TurnId>,
    partial_reasoning: BTreeSet<TurnId>,
    started_tools: BTreeSet<(TurnId, String)>,
    approvals: BTreeMap<RequestId, PendingApproval>,
    provider_approvals: BTreeMap<String, RequestId>,
    is_closed: bool,
}

impl SessionState {
    pub fn register_turn(&mut self, turn_id: TurnId) -> Result<String, DriverError> {
        if self.is_closed {
            return Err(DriverError::Closed(gatehouse_wire::HarnessKind::Claude));
        }
        if self.turns.contains(&turn_id) {
            return Err(DriverError::context("turn_id", "is already pending"));
        }
        if self.turns.len() >= MAX_PENDING_TURNS {
            return Err(DriverError::context(
                "turn_id",
                "too many turns are pending",
            ));
        }
        let uuid = turn_id.to_string();
        self.turns.push_back(turn_id);
        self.turn_uuids.insert(uuid.clone(), turn_id);
        Ok(uuid)
    }

    pub fn register_steer(&mut self, expected: TurnId, uuid: String) -> Result<(), DriverError> {
        self.ensure_open()?;
        if self.current_turn() != Some(expected) || self.turn_uuids.len() >= MAX_PENDING_TURNS {
            return Err(DriverError::context(
                "turn_id",
                "turn changed or input limit reached",
            ));
        }
        self.turn_uuids.insert(uuid, expected);
        Ok(())
    }
    pub fn discard_steer(&mut self, uuid: &str) {
        self.turn_uuids.remove(uuid);
    }

    pub fn rollback_turn(&mut self, turn_id: TurnId) {
        self.turns.retain(|candidate| *candidate != turn_id);
        self.turn_uuids.retain(|_, candidate| *candidate != turn_id);
    }

    pub fn current_turn(&self) -> Option<TurnId> {
        self.turns.front().copied()
    }

    pub fn complete_turn(&mut self, uuid: Option<&str>) -> Option<TurnId> {
        let turn_id = match uuid {
            Some(uuid) => self.turn_uuids.get(uuid).copied()?,
            None => self.current_turn()?,
        };
        self.rollback_turn(turn_id);
        self.partial_text.remove(&turn_id);
        self.partial_reasoning.remove(&turn_id);
        self.started_tools.retain(|(turn, _)| *turn != turn_id);
        Some(turn_id)
    }

    pub fn mark_partial_text(&mut self, turn_id: TurnId) {
        self.partial_text.insert(turn_id);
    }

    pub fn is_partial_text_seen(&self, turn_id: TurnId) -> bool {
        self.partial_text.contains(&turn_id)
    }

    pub fn mark_partial_reasoning(&mut self, turn_id: TurnId) {
        self.partial_reasoning.insert(turn_id);
    }

    pub fn is_partial_reasoning_seen(&self, turn_id: TurnId) -> bool {
        self.partial_reasoning.contains(&turn_id)
    }

    pub fn mark_tool_started(&mut self, turn_id: TurnId, tool_id: &str) -> bool {
        self.started_tools.insert((turn_id, tool_id.to_owned()))
    }

    pub fn initialize(
        &mut self,
        provider_session_id: ProviderSessionId,
        capabilities: &[String],
    ) -> Result<bool, DriverError> {
        if let Some(existing) = &self.provider_session_id {
            if existing != &provider_session_id {
                return Err(DriverError::protocol(
                    gatehouse_wire::HarnessKind::Claude,
                    "system/init changed the provider session ID",
                ));
            }
            return Ok(false);
        }
        self.provider_session_id = Some(provider_session_id);
        self.capabilities = capabilities.iter().cloned().collect();
        Ok(true)
    }

    pub fn is_capability_supported(&self, capability: &str) -> bool {
        self.capabilities.contains(capability)
    }

    pub fn ensure_provider_session(&self, session_id: &str) -> Result<(), DriverError> {
        let provider_session_id = self.provider_session_id.as_ref().ok_or_else(|| {
            DriverError::protocol(
                gatehouse_wire::HarnessKind::Claude,
                "received a session message before system/init",
            )
        })?;
        if provider_session_id.as_str() != session_id {
            return Err(DriverError::protocol(
                gatehouse_wire::HarnessKind::Claude,
                "provider session ID changed after system/init",
            ));
        }
        Ok(())
    }

    pub fn insert_approval(&mut self, approval: PendingApproval) -> PendingInsert {
        if self
            .provider_approvals
            .contains_key(&approval.provider_request_id)
        {
            return PendingInsert::Duplicate;
        }
        if self.approvals.len() >= MAX_PENDING_APPROVALS {
            return PendingInsert::Full;
        }
        let request_id = RequestId::new();
        self.provider_approvals
            .insert(approval.provider_request_id.clone(), request_id);
        self.approvals.insert(request_id, approval);
        PendingInsert::Added(request_id)
    }

    pub fn take_approval(&mut self, request_id: RequestId) -> Option<PendingApproval> {
        let approval = self.approvals.remove(&request_id)?;
        self.provider_approvals
            .remove(&approval.provider_request_id);
        Some(approval)
    }

    pub fn ensure_open(&self) -> Result<(), DriverError> {
        if self.is_closed {
            Err(DriverError::Closed(gatehouse_wire::HarnessKind::Claude))
        } else {
            Ok(())
        }
    }

    pub fn close(&mut self) -> bool {
        let was_closed = self.is_closed;
        self.is_closed = true;
        was_closed
    }

    pub fn reopen(&mut self) {
        self.is_closed = false;
    }

    pub fn is_closed(&self) -> bool {
        self.is_closed
    }
}
