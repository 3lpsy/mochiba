use std::collections::BTreeMap;

#[cfg(test)]
use gatehouse_webui_api::SessionStreamItem;
use gatehouse_webui_api::UserMessage;
#[cfg(test)]
use gatehouse_webui_model::{EventTimeline, TimelineError};
use gatehouse_wire::CommandId;

pub(crate) const DEFAULT_STARTUP_FAILURE: &str =
    "The harness could not start. Check the orchestrator logs for details.";

/// Ordered in-memory user message store keyed by message sequence for O(log N) SSE upserts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct MessageStore(BTreeMap<u64, UserMessage>);

impl MessageStore {
    pub(crate) fn new() -> Self {
        Self(BTreeMap::new())
    }

    pub(crate) fn replace_all(&mut self, items: impl IntoIterator<Item = UserMessage>) -> bool {
        let mut next = BTreeMap::new();
        for item in items {
            next.insert(item.sequence, item);
        }
        if self.0 == next {
            return false;
        }
        self.0 = next;
        true
    }

    pub(crate) fn is_equal_items(&self, items: &[UserMessage]) -> bool {
        if self.0.len() != items.len() {
            return false;
        }
        items
            .iter()
            .all(|item| self.0.get(&item.sequence) == Some(item))
    }

    pub(crate) fn is_unchanged_message(&self, message: &UserMessage) -> bool {
        self.0.get(&message.sequence) == Some(message)
    }

    pub(crate) fn upsert(&mut self, message: UserMessage) -> bool {
        let seq = message.sequence;
        if self.0.get(&seq) == Some(&message) {
            return false;
        }
        self.0.insert(seq, message);
        true
    }

    /// Patches delivery status in place by sequence, falling back to `command_id` if needed.
    pub(crate) fn apply_status(
        &mut self,
        sequence: u64,
        command_id: CommandId,
        delivery_status: String,
        rejection_reason: Option<String>,
    ) -> bool {
        let target_key = if self.0.contains_key(&sequence) {
            Some(sequence)
        } else {
            self.0
                .iter()
                .find_map(|(&key, m)| (m.command_id == command_id).then_some(key))
        };
        let Some(message) = target_key.and_then(|key| self.0.get_mut(&key)) else {
            return false;
        };
        if message.delivery_status == delivery_status
            && message.rejection_reason == rejection_reason
        {
            return true;
        }
        message.delivery_status = delivery_status;
        message.rejection_reason = rejection_reason;
        true
    }

    pub(crate) fn after(&self) -> u64 {
        self.0.keys().next_back().copied().unwrap_or(0)
    }

    pub(crate) fn ordered(&self) -> Vec<UserMessage> {
        self.0.values().cloned().collect()
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn is_any_rejected(&self) -> bool {
        self.0
            .values()
            .any(|message| message.delivery_status == "rejected")
    }
}

/// Action required by the transcript driver after applying one SSE frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DeltaOutcome {
    Applied,
    NeedsCatchup,
    Revoked,
    Error(String),
}

/// Applies a single decoded session SSE frame to timeline, message store, and startup status.
#[cfg(test)]
pub(crate) fn apply_session_item(
    timeline: &mut EventTimeline,
    messages: &mut MessageStore,
    startup_failure: &mut Option<String>,
    item: SessionStreamItem,
) -> DeltaOutcome {
    match item {
        SessionStreamItem::Event(envelope) => match timeline.ingest(vec![envelope]) {
            Ok(()) => DeltaOutcome::Applied,
            Err(TimelineError::Gap) => DeltaOutcome::NeedsCatchup,
            Err(err) => DeltaOutcome::Error(err.to_string()),
        },
        SessionStreamItem::Message(message) => {
            messages.upsert(message);
            DeltaOutcome::Applied
        }
        SessionStreamItem::MessageStatus {
            sequence,
            command_id,
            delivery_status,
            rejection_reason,
        } => {
            if messages.apply_status(sequence, command_id, delivery_status, rejection_reason) {
                DeltaOutcome::Applied
            } else {
                DeltaOutcome::NeedsCatchup
            }
        }
        SessionStreamItem::Status {
            status,
            failure_reason,
            ..
        } => {
            if status == "failed" && timeline.events().is_empty() && startup_failure.is_none() {
                *startup_failure =
                    Some(failure_reason.unwrap_or_else(|| DEFAULT_STARTUP_FAILURE.to_owned()));
            }
            DeltaOutcome::Applied
        }
        SessionStreamItem::Resync => DeltaOutcome::NeedsCatchup,
        SessionStreamItem::Revoked => DeltaOutcome::Revoked,
    }
}
