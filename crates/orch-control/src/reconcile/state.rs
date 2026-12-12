use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use crate::{ClientMessage, ControlError};

#[derive(Default, Clone, Serialize, Deserialize)]
pub(crate) struct ReplayState {
    #[serde(skip)]
    pub(crate) spool: Option<Arc<crate::spool::Spool>>,
    pub(crate) receipts: BTreeMap<u64, ([u8; 32], bool)>,
    #[serde(default)]
    pub(crate) filesystem_receipts: BTreeMap<u64, ClientMessage>,
    #[serde(default)]
    pub(crate) failures: BTreeMap<u64, crate::AssignmentFailure>,
    pub(crate) intent: Option<(u64, [u8; 32])>,
    pub(crate) assignments: u64,
    pub(crate) events: u64,
    pub(crate) acknowledged_events: u64,
    pub(crate) pending: VecDeque<(u64, usize, ClientMessage)>,
    pub(crate) bytes: usize,
}

impl ReplayState {
    pub(crate) fn record_result(
        &mut self,
        sequence: u64,
        fingerprint: [u8; 32],
        failure: Option<crate::AssignmentFailure>,
    ) -> Result<(), ControlError> {
        self.assignments = sequence;
        if self.receipts.len() >= 256
            && let Some((old, _)) = self.receipts.pop_first()
        {
            self.filesystem_receipts.remove(&old);
            self.failures.remove(&old);
        }
        self.receipts
            .insert(sequence, (fingerprint, failure.is_none()));
        if let Some(failure) = failure {
            self.failures.insert(sequence, failure);
        }
        self.intent = None;
        self.persist()
    }

    pub(crate) fn push(
        &mut self,
        message: ClientMessage,
        max_events: usize,
        max_bytes: usize,
    ) -> Result<(), ControlError> {
        let size = serde_json::to_vec(&message)
            .map_err(|_| ControlError::Invalid)?
            .len();
        let bytes = self
            .bytes
            .checked_add(size)
            .ok_or(ControlError::Backpressure)?;
        if self.pending.len() >= max_events || bytes > max_bytes {
            return Err(ControlError::Backpressure);
        }
        self.events = self
            .events
            .checked_add(1)
            .ok_or(ControlError::Backpressure)?;
        self.bytes = bytes;
        self.pending.push_back((self.events, size, message));
        self.persist()
    }
    pub(crate) fn acknowledge(
        &mut self,
        sequence: u64,
    ) -> Result<Vec<(gatehouse_wire::SessionId, u64)>, ControlError> {
        if sequence < self.acknowledged_events || sequence > self.events {
            return Err(ControlError::Invalid);
        }
        self.acknowledged_events = sequence;
        let mut usage_acked = BTreeMap::<gatehouse_wire::SessionId, u64>::new();
        while self
            .pending
            .front()
            .is_some_and(|(id, _, _)| *id <= sequence)
        {
            if let Some((_, size, message)) = self.pending.pop_front() {
                self.bytes -= size;
                if let ClientMessage::Event { envelope, .. }
                | ClientMessage::TurnCheckpoint { envelope, .. } = message
                    && matches!(
                        envelope.event,
                        gatehouse_wire::HarnessEvent::UsageObserved { .. }
                    )
                {
                    usage_acked
                        .entry(envelope.session_id)
                        .and_modify(|max| *max = (*max).max(envelope.sequence))
                        .or_insert(envelope.sequence);
                }
            }
        }
        self.persist()?;
        Ok(usage_acked.into_iter().collect())
    }

    pub(crate) fn recover_intent(&mut self) -> Result<(), ControlError> {
        if let Some((sequence, fingerprint)) = self.intent.take() {
            self.assignments = sequence;
            if self.receipts.len() >= 256
                && let Some((old, _)) = self.receipts.pop_first()
            {
                self.filesystem_receipts.remove(&old);
                self.failures.remove(&old);
            }
            self.receipts.insert(sequence, (fingerprint, false));
            self.failures
                .insert(sequence, crate::AssignmentFailure::Interrupted);
        }
        self.persist()
    }

    pub(crate) fn persist(&self) -> Result<(), ControlError> {
        if let Some(spool) = &self.spool {
            spool.save(self).map_err(|_| ControlError::Persistence)?;
        }
        Ok(())
    }

    pub(crate) fn ensure_valid(
        &self,
        max_events: usize,
        max_bytes: usize,
    ) -> Result<(), ControlError> {
        if self.acknowledged_events > self.events
            || self.pending.len() > max_events
            || self.bytes > max_bytes
            || self
                .failures
                .keys()
                .any(|key| !matches!(self.receipts.get(key), Some((_, false))))
            || self.receipts.len() > 256
            || self
                .receipts
                .keys()
                .any(|sequence| *sequence == 0 || *sequence > self.assignments)
            || self
                .intent
                .is_some_and(|(sequence, _)| self.assignments.checked_add(1) != Some(sequence))
        {
            return Err(ControlError::Invalid);
        }
        if serde_json::to_vec(&self.filesystem_receipts)
            .map_err(|_| ControlError::Invalid)?
            .len()
            > crate::filesystem::MAX_FILESYSTEM_RECEIPT_BYTES
        {
            return Err(ControlError::Invalid);
        }
        for (sequence, result) in &self.filesystem_receipts {
            if !self.receipts.contains_key(sequence)
                || !matches!(result,ClientMessage::FilesystemResult{sequence:id,..} if id==sequence)
            {
                return Err(ControlError::Invalid);
            }
            result.ensure_valid()?;
        }
        let mut expected = self.acknowledged_events;
        let mut bytes = 0usize;
        for (sequence, size, message) in &self.pending {
            expected = expected.checked_add(1).ok_or(ControlError::Invalid)?;
            let actual = serde_json::to_vec(message)
                .map_err(|_| ControlError::Invalid)?
                .len();
            if *sequence != expected
                || *size != actual
                || !matches!(message, ClientMessage::Event { sequence: id, .. } | ClientMessage::TurnCheckpoint{sequence:id,..} if id == sequence)
            {
                return Err(ControlError::Invalid);
            }
            message.ensure_valid()?;
            bytes = bytes.checked_add(actual).ok_or(ControlError::Invalid)?;
        }
        if expected != self.events || bytes != self.bytes {
            return Err(ControlError::Invalid);
        }
        Ok(())
    }
}
