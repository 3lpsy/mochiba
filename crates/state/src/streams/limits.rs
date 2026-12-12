use crate::ServerError;
use gatehouse_wire::ActorId;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

pub const MAX_STREAMS_PER_ACTOR: usize = 16;
pub const MAX_STREAMS_GLOBAL: usize = 1024;

#[derive(Default)]
struct LimitState {
    global: usize,
    per_actor: BTreeMap<ActorId, usize>,
}

#[derive(Default)]
pub(super) struct StreamLimits {
    state: Mutex<LimitState>,
}

impl StreamLimits {
    pub(super) fn acquire(
        limits: &Arc<Self>,
        actor_id: ActorId,
    ) -> Result<StreamPermit, ServerError> {
        let mut state = limits
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let actor_count = state.per_actor.get(&actor_id).copied().unwrap_or(0);
        if state.global >= MAX_STREAMS_GLOBAL || actor_count >= MAX_STREAMS_PER_ACTOR {
            return Err(ServerError::TooManyRequests);
        }
        state.global += 1;
        state.per_actor.insert(actor_id, actor_count + 1);
        Ok(StreamPermit {
            limits: Arc::clone(limits),
            actor_id,
        })
    }

    pub(super) fn active_global(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .global
    }

    pub(super) fn active_for_actor(&self, actor_id: ActorId) -> usize {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .per_actor
            .get(&actor_id)
            .copied()
            .unwrap_or(0)
    }

    fn release(&self, actor_id: ActorId) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.global = state.global.saturating_sub(1);
        if let Some(count) = state.per_actor.get_mut(&actor_id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                state.per_actor.remove(&actor_id);
            }
        }
    }
}

/// RAII stream slot that atomically releases actor and global quotas on drop.
pub struct StreamPermit {
    limits: Arc<StreamLimits>,
    actor_id: ActorId,
}

impl Drop for StreamPermit {
    fn drop(&mut self) {
        self.limits.release(self.actor_id);
    }
}
