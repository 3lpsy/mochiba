use gatehouse_wire::{EnsureValid, EventEnvelope, SessionId};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct EventTimeline {
    session_id: SessionId,
    events: Vec<EventEnvelope>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TimelineError {
    #[error("Event belongs to another session or is invalid.")]
    Invalid,
    #[error("Event history conflicts with an earlier response.")]
    Conflict,
    #[error("Some events have not arrived yet. Refresh history.")]
    Gap,
    #[error("History reached the browser limit. Load a smaller range.")]
    Capacity,
}
impl EventTimeline {
    pub fn new(session_id: SessionId) -> Self {
        Self {
            session_id,
            events: Vec::new(),
        }
    }
    pub fn events(&self) -> &[EventEnvelope] {
        &self.events
    }
    pub fn after(&self) -> u64 {
        self.events.last().map_or(0, |event| event.sequence)
    }
    /// Validate a whole page before publishing it, preserving the last good cursor on error.
    pub fn ingest(&mut self, page: Vec<EventEnvelope>) -> Result<(), TimelineError> {
        if page.len() > 1000 {
            return Err(TimelineError::Capacity);
        }
        let mut ordered = BTreeMap::new();
        for event in page {
            if event.session_id != self.session_id || event.ensure_valid().is_err() {
                return Err(TimelineError::Invalid);
            }
            if let Some(prior) = ordered.insert(event.sequence, event.clone())
                && prior != event
            {
                return Err(TimelineError::Conflict);
            }
        }
        let mut next = self.after();
        let mut append = Vec::new();
        for (sequence, event) in ordered {
            if sequence <= self.after() {
                if self.events.iter().find(|prior| prior.sequence == sequence) != Some(&event) {
                    return Err(TimelineError::Conflict);
                }
                continue;
            }
            if next.checked_add(1) != Some(sequence) {
                return Err(TimelineError::Gap);
            }
            append.push(event);
            next = sequence;
        }
        if self.events.len() + append.len() > 20_000 {
            return Err(TimelineError::Capacity);
        }
        self.events.extend(append);
        Ok(())
    }
}
