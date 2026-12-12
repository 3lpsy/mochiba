use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::sync::Arc;

use orch_runtime::{BackendKind, ExecutionBackend};

use crate::CoreError;

#[derive(Clone, Default)]
pub struct BackendRegistry {
    backends: BTreeMap<BackendKind, Arc<dyn ExecutionBackend>>,
}

impl BackendRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, backend: Arc<dyn ExecutionBackend>) -> Result<(), CoreError> {
        let kind = backend.kind();
        match self.backends.entry(kind) {
            Entry::Vacant(entry) => {
                entry.insert(backend);
                Ok(())
            }
            Entry::Occupied(_) => Err(CoreError::Conflict("execution backend is duplicated")),
        }
    }

    pub fn get(&self, kind: BackendKind) -> Result<Arc<dyn ExecutionBackend>, CoreError> {
        self.backends
            .get(&kind)
            .cloned()
            .ok_or(CoreError::Conflict("execution backend is not configured"))
    }
}
