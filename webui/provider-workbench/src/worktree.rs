use dioxus::dioxus_core::current_scope_id;
use dioxus::prelude::*;
use futures_util::lock::{Mutex, OwnedMutexLockFuture};
use std::sync::Arc;

/// Serializes background worktree reads against interactive git reviews.
#[derive(Clone)]
pub struct WorktreeRequests {
    pub scope: ScopeId,
    queue: Arc<Mutex<()>>,
}

impl WorktreeRequests {
    pub fn new() -> Self {
        Self {
            scope: current_scope_id(),
            queue: Arc::default(),
        }
    }

    pub fn reserve(&self) -> OwnedMutexLockFuture<()> {
        self.queue.clone().lock_owned()
    }
}

impl Default for WorktreeRequests {
    fn default() -> Self {
        Self::new()
    }
}
