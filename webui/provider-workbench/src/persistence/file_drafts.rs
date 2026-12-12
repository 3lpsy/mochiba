//! Reload-safe bounded persistence for dirty workspace file editor drafts.

use std::collections::BTreeMap;

use gatehouse_wire::{ActorId, SessionId};
use serde::{Deserialize, Serialize};

use super::storage::{
    BrowserStorage, SCHEMA_VERSION, StorageBackend, StorageError, key_file_drafts,
};

pub const MAX_FILE_DRAFTS: usize = 20;
pub const MAX_FILE_DRAFT_BYTES: usize = 256 * 1024;
pub const MAX_FILE_DRAFTS_TOTAL_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDraft {
    pub session_id: SessionId,
    pub path: String,
    pub base_version: String,
    pub text: String,
    #[serde(default)]
    pub updated_at_ms: u64,
}

impl FileDraft {
    fn estimated_bytes(&self) -> usize {
        self.path.len() + self.base_version.len() + self.text.len() + 64
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedFileDrafts {
    version: u32,
    #[serde(default)]
    drafts: Vec<FileDraft>,
}

/// Bounded store of dirty workspace file drafts keyed by `(session_id, path)`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileDraftStore {
    entries: BTreeMap<(SessionId, String), FileDraft>,
}

impl FileDraftStore {
    pub fn from_json(raw: &str) -> Self {
        let Ok(parsed) = serde_json::from_str::<PersistedFileDrafts>(raw) else {
            return Self::default();
        };
        if parsed.version != SCHEMA_VERSION {
            return Self::default();
        }
        let mut store = Self::default();
        for draft in parsed.drafts {
            if !draft.path.is_empty() && draft.text.len() <= MAX_FILE_DRAFT_BYTES {
                store
                    .entries
                    .insert((draft.session_id, draft.path.clone()), draft);
            }
        }
        store.enforce_limits();
        store
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(&PersistedFileDrafts {
            version: SCHEMA_VERSION,
            drafts: self.entries.values().cloned().collect(),
        })
    }

    pub fn load(actor_id: ActorId) -> Self {
        Self::load_with(&BrowserStorage, actor_id)
    }

    pub fn load_with(backend: &impl StorageBackend, actor_id: ActorId) -> Self {
        backend
            .get(&key_file_drafts(actor_id))
            .map_or_else(Self::default, |raw| Self::from_json(&raw))
    }

    pub fn save(&self, actor_id: ActorId) {
        let mut storage = BrowserStorage;
        self.save_with(&mut storage, actor_id);
    }

    pub fn save_with(&self, backend: &mut impl StorageBackend, actor_id: ActorId) {
        let key = key_file_drafts(actor_id);
        if self.entries.is_empty() {
            backend.remove(&key);
            return;
        }
        let mut working = self.clone();
        working.enforce_limits();
        loop {
            let Ok(json) = working.to_json() else {
                return;
            };
            match backend.set(&key, &json) {
                Ok(()) | Err(StorageError::Unavailable) => return,
                Err(StorageError::QuotaExceeded) => {
                    if !working.evict_oldest() {
                        backend.remove(&key);
                        return;
                    }
                }
            }
        }
    }

    pub fn get(&self, session_id: SessionId, path: &str) -> Option<&FileDraft> {
        self.entries.get(&(session_id, path.to_owned()))
    }

    pub fn is_dirty(&self, session_id: SessionId, path: &str) -> bool {
        self.entries.contains_key(&(session_id, path.to_owned()))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Inserts or updates a draft unless its text exceeds `MAX_FILE_DRAFT_BYTES`.
    pub fn upsert(&mut self, draft: FileDraft) -> bool {
        if draft.path.is_empty() || draft.text.len() > MAX_FILE_DRAFT_BYTES {
            return false;
        }
        self.entries
            .insert((draft.session_id, draft.path.clone()), draft);
        self.enforce_limits();
        true
    }

    pub fn remove(&mut self, session_id: SessionId, path: &str) -> bool {
        self.entries
            .remove(&(session_id, path.to_owned()))
            .is_some()
    }

    /// Updates exact file matches and `{old}/` directory prefix matches on workspace rename.
    pub fn rename(&mut self, session_id: SessionId, old: &str, new: &str) -> bool {
        let prefix = format!("{old}/");
        let matching: Vec<(String, String)> = self
            .entries
            .keys()
            .filter(|(sid, _)| *sid == session_id)
            .filter_map(|(_, path)| {
                if path == old {
                    Some((path.clone(), new.to_owned()))
                } else {
                    path.strip_prefix(&prefix)
                        .map(|rest| (path.clone(), format!("{new}/{rest}")))
                }
            })
            .collect();
        if matching.is_empty() {
            return false;
        }
        for (old_path, new_path) in matching {
            if let Some(mut draft) = self.entries.remove(&(session_id, old_path)) {
                draft.path.clone_from(&new_path);
                self.entries.insert((session_id, new_path), draft);
            }
        }
        true
    }

    /// Removes exact file matches and `{target}/` directory prefix matches on workspace delete.
    pub fn remove_path_or_prefix(&mut self, session_id: SessionId, target: &str) -> bool {
        let prefix = format!("{target}/");
        let before = self.entries.len();
        self.entries.retain(|(sid, path), _| {
            *sid != session_id || (path != target && !path.starts_with(&prefix))
        });
        self.entries.len() != before
    }

    /// Copies dirty drafts from `from` to `to` during an agent-switch handoff.
    pub fn migrate_session(&mut self, from: SessionId, to: SessionId) {
        let copied: Vec<FileDraft> = self
            .entries
            .values()
            .filter(|draft| draft.session_id == from)
            .cloned()
            .map(|mut draft| {
                draft.session_id = to;
                draft
            })
            .collect();
        for draft in copied {
            self.entries.insert((to, draft.path.clone()), draft);
        }
        self.enforce_limits();
    }

    pub fn evict_oldest(&mut self) -> bool {
        let oldest = self
            .entries
            .iter()
            .min_by_key(|(key, draft)| (draft.updated_at_ms, *key))
            .map(|(key, _)| key.clone());
        oldest.is_some_and(|key| self.entries.remove(&key).is_some())
    }

    fn total_bytes(&self) -> usize {
        self.entries.values().map(FileDraft::estimated_bytes).sum()
    }

    fn enforce_limits(&mut self) {
        while self.entries.len() > MAX_FILE_DRAFTS
            || self.total_bytes() > MAX_FILE_DRAFTS_TOTAL_BYTES
        {
            if !self.evict_oldest() {
                break;
            }
        }
    }
}
