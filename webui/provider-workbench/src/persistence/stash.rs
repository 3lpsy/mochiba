//! Persistent 100-slot composer stash store supporting text and uploaded attachments.

use std::collections::BTreeSet;

use gatehouse_wire::{ActorId, RequestId, SessionAttachment, SessionId};
use serde::{Deserialize, Serialize};

use super::storage::{
    BrowserStorage, SCHEMA_VERSION, StorageBackend, StorageError, clamp_utf8, key_composer_stash,
};

pub const MAX_STASH_ENTRIES: usize = 100;
pub const MAX_STASH_TEXT_BYTES: usize = 64 * 1024;
pub const MAX_STASH_ATTACHMENTS: usize = 100;
pub const MAX_STASH_TOTAL_BYTES: usize = 1536 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashEntry {
    pub id: RequestId,
    #[serde(default)]
    pub session_id: Option<SessionId>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<SessionAttachment>,
    #[serde(default)]
    pub created_at_ms: u64,
}

impl StashEntry {
    fn estimated_bytes(&self) -> usize {
        self.text.len()
            + self
                .attachments
                .iter()
                .map(|att| att.filename.len() + att.media_type.len() + 128)
                .sum::<usize>()
            + 64
    }
}

/// Persistent bounded composer stash holding up to 100 text+attachment entries per user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposerStashStore {
    pub version: u32,
    #[serde(default)]
    entries: Vec<StashEntry>,
}

impl Default for ComposerStashStore {
    fn default() -> Self {
        Self {
            version: SCHEMA_VERSION,
            entries: Vec::new(),
        }
    }
}

impl ComposerStashStore {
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
            .get(&key_composer_stash(actor_id))
            .map_or_else(Self::default, |raw| Self::from_json(&raw))
    }

    pub fn save(&self, actor_id: ActorId) {
        let mut storage = BrowserStorage;
        self.save_with(&mut storage, actor_id);
    }

    pub fn save_with(&self, backend: &mut impl StorageBackend, actor_id: ActorId) {
        let key = key_composer_stash(actor_id);
        if self.entries.is_empty() {
            backend.remove(&key);
            return;
        }
        let mut working = self.clone();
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

    pub fn save_entry(
        &mut self,
        session_id: Option<SessionId>,
        text: String,
        mut attachments: Vec<SessionAttachment>,
        now_ms: u64,
    ) -> Result<&StashEntry, &'static str> {
        dedup_attachments(&mut attachments);
        if text.trim().is_empty() && attachments.is_empty() {
            return Err("Write a draft or attach a file before using /stash.");
        }
        if text.len() > MAX_STASH_TEXT_BYTES {
            return Err("Stashed drafts are limited to 64 KiB of text.");
        }
        if attachments.len() > MAX_STASH_ATTACHMENTS {
            return Err("A stash entry can hold at most 100 attachments.");
        }
        if self.entries.len() >= MAX_STASH_ENTRIES {
            return Err(
                "The stash holds 100 drafts. Recall or delete a draft from /stashes to make room.",
            );
        }
        let entry = StashEntry {
            id: RequestId::new(),
            session_id,
            text,
            attachments,
            created_at_ms: now_ms,
        };
        if self.total_bytes() + entry.estimated_bytes() > MAX_STASH_TOTAL_BYTES {
            return Err("Stash storage limit reached. Delete older stashes to make room.");
        }
        self.entries.push(entry);
        Ok(self.entries.last().expect("entry just pushed"))
    }

    pub fn is_session_stashed(&self, session_id: Option<SessionId>) -> bool {
        self.entries.iter().any(|e| e.session_id == session_id)
    }

    pub fn recall(&mut self, session_id: Option<SessionId>) -> Option<StashEntry> {
        let idx = self
            .entries
            .iter()
            .rposition(|e| e.session_id == session_id)?;
        Some(self.entries.remove(idx))
    }

    pub fn take_by_id(&mut self, id: RequestId) -> Option<StashEntry> {
        let idx = self.entries.iter().position(|e| e.id == id)?;
        Some(self.entries.remove(idx))
    }

    pub fn delete_by_id(&mut self, id: RequestId) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != before
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn entries(&self) -> &[StashEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// True if any saved stash entry still references `attachment_id`.
    pub fn is_attachment_referenced(&self, attachment_id: RequestId) -> bool {
        self.entries.iter().any(|entry| {
            entry
                .attachments
                .iter()
                .any(|att| att.attachment_id == attachment_id)
        })
    }

    /// Searches stash entries newest-first by text or attachment filename.
    pub fn search(&self, query: &str) -> Vec<&StashEntry> {
        let needle = query.trim().to_lowercase();
        self.entries
            .iter()
            .rev()
            .filter(|entry| {
                needle.is_empty()
                    || entry.text.to_lowercase().contains(&needle)
                    || entry
                        .attachments
                        .iter()
                        .any(|att| att.filename.to_lowercase().contains(&needle))
            })
            .collect()
    }

    pub fn evict_oldest(&mut self) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        self.entries.remove(0);
        true
    }

    fn total_bytes(&self) -> usize {
        self.entries.iter().map(StashEntry::estimated_bytes).sum()
    }

    fn sanitize(&mut self) {
        for entry in &mut self.entries {
            entry.text = clamp_utf8(&entry.text, MAX_STASH_TEXT_BYTES);
            dedup_attachments(&mut entry.attachments);
            entry.attachments.truncate(MAX_STASH_ATTACHMENTS);
        }
        self.entries
            .retain(|entry| !entry.text.trim().is_empty() || !entry.attachments.is_empty());
        while self.entries.len() > MAX_STASH_ENTRIES || self.total_bytes() > MAX_STASH_TOTAL_BYTES {
            self.entries.remove(0);
        }
    }
}

fn dedup_attachments(list: &mut Vec<SessionAttachment>) {
    let mut seen = BTreeSet::new();
    list.retain(|att| seen.insert(att.attachment_id));
}
