//! Bounded persistence for composer text and uploaded attachment drafts.

use std::collections::BTreeMap;

use gatehouse_wire::{ActorId, SessionAttachment, SessionId};
use serde::{Deserialize, Serialize};

use super::storage::{
    BrowserStorage, SCHEMA_VERSION, StorageBackend, StorageError, clamp_utf8, key_composer_drafts,
};

pub const MAX_COMPOSER_DRAFT_SESSIONS: usize = 50;
pub const MAX_COMPOSER_DRAFT_TEXT_BYTES: usize = 64 * 1024;
pub const MAX_COMPOSER_DRAFT_ATTACHMENTS: usize = 100;
pub const MAX_COMPOSER_DRAFT_TOTAL_BYTES: usize = 1024 * 1024;

const NEW_SESSION_KEY: &str = "__new__";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedComposerDraft {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<SessionAttachment>,
    #[serde(default)]
    pub updated_at_ms: u64,
}

impl PersistedComposerDraft {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.attachments.is_empty()
    }

    fn estimated_bytes(&self) -> usize {
        self.text.len()
            + self
                .attachments
                .iter()
                .map(|att| att.filename.len() + att.media_type.len() + 128)
                .sum::<usize>()
    }
}

/// Bounded per-session composer draft store serialized under schema version 1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposerDraftStore {
    pub version: u32,
    #[serde(default)]
    entries: BTreeMap<String, PersistedComposerDraft>,
}

impl Default for ComposerDraftStore {
    fn default() -> Self {
        Self {
            version: SCHEMA_VERSION,
            entries: BTreeMap::new(),
        }
    }
}

impl ComposerDraftStore {
    pub fn from_json(raw: &str) -> Self {
        let Ok(mut store) = serde_json::from_str::<Self>(raw) else {
            return Self::default();
        };
        if store.version != SCHEMA_VERSION {
            return Self::default();
        }
        store.sanitize();
        store
    }

    pub fn load(actor_id: ActorId) -> Self {
        Self::load_with(&BrowserStorage, actor_id)
    }

    pub fn load_with(backend: &impl StorageBackend, actor_id: ActorId) -> Self {
        backend
            .get(&key_composer_drafts(actor_id))
            .map_or_else(Self::default, |raw| Self::from_json(&raw))
    }

    pub fn save(&self, actor_id: ActorId) {
        let mut storage = BrowserStorage;
        self.save_with(&mut storage, actor_id);
    }

    /// Saves with LRU eviction retry on `QuotaExceededError`.
    pub fn save_with(&self, backend: &mut impl StorageBackend, actor_id: ActorId) {
        let key = key_composer_drafts(actor_id);
        if self.entries.is_empty() {
            backend.remove(&key);
            return;
        }
        let mut working = self.clone();
        working.enforce_limits();
        loop {
            let Ok(json) = serde_json::to_string(&working) else {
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

    pub fn set_draft(
        &mut self,
        session: Option<SessionId>,
        text: &str,
        mut attachments: Vec<SessionAttachment>,
        now_ms: u64,
    ) {
        let key = session_key(session);
        let text = clamp_utf8(text, MAX_COMPOSER_DRAFT_TEXT_BYTES);
        dedup_attachments(&mut attachments);
        attachments.truncate(MAX_COMPOSER_DRAFT_ATTACHMENTS);
        let draft = PersistedComposerDraft {
            text,
            attachments,
            updated_at_ms: now_ms,
        };
        if draft.is_empty() {
            self.entries.remove(&key);
            return;
        }
        self.entries.insert(key, draft);
        self.enforce_limits();
    }

    pub fn get(&self, session: Option<SessionId>) -> Option<&PersistedComposerDraft> {
        self.entries.get(&session_key(session))
    }

    pub fn remove(&mut self, session: Option<SessionId>) {
        self.entries.remove(&session_key(session));
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (Option<SessionId>, &PersistedComposerDraft)> {
        self.entries
            .iter()
            .filter_map(|(k, v)| parse_session_key(k).ok().map(|sid| (sid, v)))
    }

    pub fn evict_oldest(&mut self) -> bool {
        let oldest = self
            .entries
            .iter()
            .min_by_key(|(key, entry)| (entry.updated_at_ms, (*key).clone()))
            .map(|(key, _)| key.clone());
        oldest.is_some_and(|key| self.entries.remove(&key).is_some())
    }

    fn sanitize(&mut self) {
        self.entries.retain(|k, entry| {
            if parse_session_key(k).is_err() {
                return false;
            }
            entry.text = clamp_utf8(&entry.text, MAX_COMPOSER_DRAFT_TEXT_BYTES);
            dedup_attachments(&mut entry.attachments);
            entry.attachments.truncate(MAX_COMPOSER_DRAFT_ATTACHMENTS);
            !entry.is_empty()
        });
        self.enforce_limits();
    }

    fn total_bytes(&self) -> usize {
        self.entries
            .iter()
            .map(|(k, v)| k.len() + v.estimated_bytes())
            .sum()
    }

    fn enforce_limits(&mut self) {
        while self.entries.len() > MAX_COMPOSER_DRAFT_SESSIONS
            || self.total_bytes() > MAX_COMPOSER_DRAFT_TOTAL_BYTES
        {
            if !self.evict_oldest() {
                break;
            }
        }
    }
}

fn session_key(session: Option<SessionId>) -> String {
    session.map_or_else(|| NEW_SESSION_KEY.to_owned(), |id| id.to_string())
}

fn parse_session_key(key: &str) -> Result<Option<SessionId>, ()> {
    if key == NEW_SESSION_KEY {
        return Ok(None);
    }
    key.parse::<SessionId>().map(Some).map_err(|_| ())
}

fn dedup_attachments(list: &mut Vec<SessionAttachment>) {
    let mut seen = std::collections::BTreeSet::new();
    list.retain(|att| seen.insert(att.attachment_id));
}
