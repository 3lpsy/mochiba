use std::collections::{BTreeMap, BTreeSet};

use gatehouse_wire::{RequestId, TurnId};
use orch_driver::DriverError;

use crate::error;

const MAX_TRACKED_PARTS: usize = 4_096;
const MAX_PENDING_REQUESTS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PendingRequest {
    Approval { provider_id: String },
    Question { provider_id: String, count: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PartKind {
    Text,
    Reasoning,
}

#[derive(Default)]
pub(super) struct MappingState {
    pub(super) is_plan: bool,
    current_turn: Option<TurnId>,
    parts: BTreeMap<String, PartKind>,
    started_tools: BTreeSet<String>,
    completed_tools: BTreeSet<String>,
    pending_requests: BTreeMap<RequestId, PendingRequest>,
}

impl MappingState {
    pub(super) fn new(is_plan: bool) -> Self {
        Self {
            is_plan,
            ..Self::default()
        }
    }

    pub(super) fn begin_turn(&mut self, turn_id: TurnId) -> Result<(), DriverError> {
        if self.current_turn.is_some() {
            return Err(error::protocol(
                "OpenCode cannot accept a second prompt while a turn is active",
            ));
        }
        self.current_turn = Some(turn_id);
        self.parts.clear();
        self.started_tools.clear();
        self.completed_tools.clear();
        Ok(())
    }

    pub(super) fn cancel_turn(&mut self, turn_id: TurnId) {
        if self.current_turn == Some(turn_id) {
            self.current_turn = None;
        }
    }

    pub(super) fn finish_turn(&mut self) -> Option<TurnId> {
        self.current_turn.take()
    }

    pub(super) fn current_turn(&self) -> Option<TurnId> {
        self.current_turn
    }

    pub(super) fn remember_part(
        &mut self,
        part_id: String,
        kind: PartKind,
    ) -> Result<(), DriverError> {
        if self.parts.len() >= MAX_TRACKED_PARTS && !self.parts.contains_key(&part_id) {
            return Err(error::protocol("OpenCode emitted too many message parts"));
        }
        self.parts.insert(part_id, kind);
        Ok(())
    }

    pub(super) fn part_kind(&self, part_id: &str) -> Option<PartKind> {
        self.parts.get(part_id).copied()
    }

    pub(super) fn start_tool(&mut self, tool_id: &str) -> bool {
        self.started_tools.insert(tool_id.to_owned())
    }

    pub(super) fn complete_tool(&mut self, tool_id: &str) -> bool {
        self.completed_tools.insert(tool_id.to_owned())
    }

    pub(super) fn insert_pending(
        &mut self,
        request_id: RequestId,
        request: PendingRequest,
    ) -> Result<(), DriverError> {
        if self.pending_requests.len() >= MAX_PENDING_REQUESTS {
            return Err(error::protocol(
                "OpenCode emitted too many pending interaction requests",
            ));
        }
        self.pending_requests.insert(request_id, request);
        Ok(())
    }

    pub(super) fn pending(&self, request_id: RequestId) -> Option<PendingRequest> {
        self.pending_requests.get(&request_id).cloned()
    }

    pub(super) fn complete_pending(&mut self, request_id: RequestId) {
        self.pending_requests.remove(&request_id);
    }
}
