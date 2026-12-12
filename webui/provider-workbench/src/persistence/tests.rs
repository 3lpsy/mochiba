use std::collections::BTreeMap;

use gatehouse_wire::{ActorId, AttachmentKind, RequestId, SessionAttachment, SessionId};

use super::*;
use crate::LaunchPreferences;

#[derive(Default)]
struct MemoryStorage {
    data: BTreeMap<String, String>,
    max_value_bytes: Option<usize>,
}

impl StorageBackend for MemoryStorage {
    fn get(&self, key: &str) -> Option<String> {
        self.data.get(key).cloned()
    }

    fn set(&mut self, key: &str, value: &str) -> Result<(), StorageError> {
        if self.max_value_bytes.is_some_and(|cap| value.len() > cap) {
            return Err(StorageError::QuotaExceeded);
        }
        self.data.insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    fn remove(&mut self, key: &str) {
        self.data.remove(key);
    }
}

fn sample_attachment(session_id: SessionId, filename: &str) -> SessionAttachment {
    SessionAttachment {
        attachment_id: RequestId::new(),
        session_id,
        filename: filename.to_owned(),
        media_type: "text/plain".to_owned(),
        kind: AttachmentKind::Text,
        byte_size: 42,
        sha256: "a".repeat(64),
        width: None,
        height: None,
        has_preview: false,
        created_at_unix_seconds: 1_760_000_000,
    }
}

#[test]
fn composer_drafts_round_trip_prune_and_evict_lru() {
    let actor = ActorId::new();
    let session = SessionId::new();
    let att = sample_attachment(session, "notes.txt");
    let mut storage = MemoryStorage::default();

    let mut store = ComposerDraftStore::default();
    store.set_draft(Some(session), "hello world", vec![att.clone()], 100);
    store.set_draft(None, "new thread draft", vec![], 200);
    store.save_with(&mut storage, actor);

    let loaded = ComposerDraftStore::load_with(&storage, actor);
    assert_eq!(loaded.get(Some(session)).unwrap().text, "hello world");
    assert_eq!(loaded.get(Some(session)).unwrap().attachments, vec![att]);
    assert_eq!(loaded.get(None).unwrap().text, "new thread draft");

    // Empty text + no attachments prunes the entry.
    let mut pruned = loaded;
    pruned.set_draft(Some(session), "   ", vec![], 300);
    assert!(pruned.get(Some(session)).is_none());

    // 50-session LRU cap evicts the oldest entries.
    let mut many = ComposerDraftStore::default();
    let mut ids = Vec::new();
    for i in 0..55_u64 {
        let sid = SessionId::new();
        ids.push(sid);
        many.set_draft(Some(sid), &format!("draft {i}"), vec![], i + 1);
    }
    assert_eq!(many.len(), MAX_COMPOSER_DRAFT_SESSIONS);
    for evicted in &ids[..5] {
        assert!(many.get(Some(*evicted)).is_none());
    }
    assert!(many.get(Some(ids[54])).is_some());
}

#[test]
fn composer_drafts_corrupt_or_unknown_version_falls_back_to_default() {
    assert!(ComposerDraftStore::from_json("not valid json").is_empty());
    assert!(ComposerDraftStore::from_json(r#"{"version":99,"entries":{}}"#).is_empty());
}

#[test]
fn composer_drafts_quota_exceeded_evicts_oldest_until_it_fits() {
    let actor = ActorId::new();
    let s1 = SessionId::new();
    let s2 = SessionId::new();
    let mut store = ComposerDraftStore::default();
    store.set_draft(Some(s1), &"a".repeat(200), vec![], 10);
    store.set_draft(Some(s2), &"b".repeat(200), vec![], 20);

    let mut storage = MemoryStorage {
        max_value_bytes: Some(340),
        ..Default::default()
    };
    store.save_with(&mut storage, actor);

    let loaded = ComposerDraftStore::load_with(&storage, actor);
    assert!(loaded.get(Some(s1)).is_none());
    assert_eq!(loaded.get(Some(s2)).unwrap().text, "b".repeat(200));
}

#[test]
fn launch_preferences_omit_non_explicit_profile() {
    let actor = ActorId::new();
    let mut storage = MemoryStorage::default();

    let implicit = LaunchPreferences {
        profile: "01960000-0000-7000-8000-000000000001".into(),
        is_profile_explicit: false,
        harness: "codex".into(),
        workspace: "ws-1".into(),
        model: "gpt-5".into(),
        ..LaunchPreferences::default()
    };
    save_launch_preferences_with(&mut storage, actor, &implicit);
    let raw = storage.get(&key_launch_prefs(actor)).unwrap();
    assert!(!raw.contains("01960000-0000-7000-8000-000000000001"));
    let loaded = load_launch_preferences_with(&storage, actor);
    assert_eq!(loaded.profile, "");
    assert!(!loaded.is_profile_explicit);
    assert_eq!(loaded.harness, "codex");
    assert_eq!(loaded.workspace, "ws-1");
    assert_eq!(loaded.model, "gpt-5");

    let explicit = LaunchPreferences {
        account: "acct-billing-1".into(),
        is_runtime_account_explicit: true,
        profile: "01960000-0000-7000-8000-000000000001".into(),
        is_profile_explicit: true,
        ..LaunchPreferences::default()
    };
    save_launch_preferences_with(&mut storage, actor, &explicit);
    let loaded_explicit = load_launch_preferences_with(&storage, actor);
    assert_eq!(loaded_explicit.account, "");
    assert!(!loaded_explicit.is_runtime_account_explicit);
    assert_eq!(
        loaded_explicit.profile,
        "01960000-0000-7000-8000-000000000001"
    );
    assert!(loaded_explicit.is_profile_explicit);
}

#[test]
fn stash_enforces_100_cap_search_and_attachment_references() {
    let session = SessionId::new();
    let att = sample_attachment(session, "architecture-diagram.png");
    let att_id = att.attachment_id;
    let mut stash = ComposerStashStore::default();

    assert!(
        stash
            .save_entry(Some(session), "  ".into(), vec![], 1)
            .is_err()
    );

    stash
        .save_entry(Some(session), "check diagram".into(), vec![att.clone()], 10)
        .expect("first stash");
    assert!(stash.is_attachment_referenced(att_id));

    for i in 1..MAX_STASH_ENTRIES {
        stash
            .save_entry(Some(session), format!("item {i}"), vec![], 10 + i as u64)
            .expect("within 100 cap");
    }
    assert_eq!(stash.len(), MAX_STASH_ENTRIES);
    assert!(
        stash
            .save_entry(Some(session), "101st".into(), vec![], 999)
            .is_err()
    );

    let hits = stash.search("architecture-diagram");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].text, "check diagram");

    let recalled = stash.recall(Some(session)).expect("recalled newest");
    assert_eq!(recalled.text, "item 99");
    assert!(stash.is_attachment_referenced(att_id));

    let first_id = stash.entries()[0].id;
    assert!(stash.delete_by_id(first_id));
    assert!(!stash.is_attachment_referenced(att_id));
}

#[test]
fn file_drafts_round_trip_rename_delete_and_caps() {
    let actor = ActorId::new();
    let session = SessionId::new();
    let other_session = SessionId::new();
    let mut storage = MemoryStorage::default();
    let mut store = FileDraftStore::default();

    assert!(store.upsert(FileDraft {
        session_id: session,
        path: "src/app.rs".into(),
        base_version: "v1".into(),
        text: "fn main() {}".into(),
        updated_at_ms: 10,
    }));
    assert!(store.upsert(FileDraft {
        session_id: session,
        path: "src/sub/mod.rs".into(),
        base_version: "v2".into(),
        text: "pub mod a;".into(),
        updated_at_ms: 20,
    }));
    assert!(store.upsert(FileDraft {
        session_id: other_session,
        path: "src/app.rs".into(),
        base_version: "v9".into(),
        text: "other".into(),
        updated_at_ms: 30,
    }));
    // Oversized file draft rejected.
    assert!(!store.upsert(FileDraft {
        session_id: session,
        path: "big.txt".into(),
        base_version: "v1".into(),
        text: "x".repeat(MAX_FILE_DRAFT_BYTES + 1),
        updated_at_ms: 40,
    }));

    assert!(store.rename(session, "src", "crates/core"));
    assert!(!store.is_dirty(session, "src/app.rs"));
    assert!(store.is_dirty(session, "crates/core/app.rs"));
    assert!(store.is_dirty(session, "crates/core/sub/mod.rs"));
    assert!(store.is_dirty(other_session, "src/app.rs"));

    store.save_with(&mut storage, actor);
    let mut loaded = FileDraftStore::load_with(&storage, actor);
    assert_eq!(
        loaded
            .get(session, "crates/core/app.rs")
            .unwrap()
            .base_version,
        "v1"
    );
    assert!(loaded.remove_path_or_prefix(session, "crates/core"));
    assert!(!loaded.is_dirty(session, "crates/core/app.rs"));
    assert!(!loaded.is_dirty(session, "crates/core/sub/mod.rs"));
    assert!(loaded.is_dirty(other_session, "src/app.rs"));

    // 20-file cap evicts oldest.
    let mut capped = FileDraftStore::default();
    for i in 0..25_u64 {
        assert!(capped.upsert(FileDraft {
            session_id: session,
            path: format!("f{i}.rs"),
            base_version: "v1".into(),
            text: "ok".into(),
            updated_at_ms: i + 1,
        }));
    }
    assert_eq!(capped.len(), MAX_FILE_DRAFTS);
    assert!(!capped.is_dirty(session, "f0.rs"));
    assert!(capped.is_dirty(session, "f24.rs"));
}

#[test]
fn clear_user_persistence_only_clears_target_actor() {
    let actor_a = ActorId::new();
    let actor_b = ActorId::new();
    let session = SessionId::new();
    let mut storage = MemoryStorage::default();

    let mut drafts = ComposerDraftStore::default();
    drafts.set_draft(Some(session), "secret", vec![], 10);
    drafts.save_with(&mut storage, actor_a);
    drafts.save_with(&mut storage, actor_b);

    let mut stash = ComposerStashStore::default();
    stash
        .save_entry(Some(session), "stashed".into(), vec![], 10)
        .unwrap();
    stash.save_with(&mut storage, actor_a);
    stash.save_with(&mut storage, actor_b);

    let mut files = FileDraftStore::default();
    files.upsert(FileDraft {
        session_id: session,
        path: "a.rs".into(),
        base_version: "v1".into(),
        text: "dirty".into(),
        updated_at_ms: 10,
    });
    files.save_with(&mut storage, actor_a);
    files.save_with(&mut storage, actor_b);

    save_launch_preferences_with(&mut storage, actor_a, &LaunchPreferences::default());
    save_launch_preferences_with(&mut storage, actor_b, &LaunchPreferences::default());
    let dev_id = RequestId::new();
    save_push_device_id_with(&mut storage, actor_a, dev_id);
    save_push_device_id_with(&mut storage, actor_b, dev_id);

    clear_user_persistence_with(&mut storage, actor_a);

    assert!(ComposerDraftStore::load_with(&storage, actor_a).is_empty());
    assert!(ComposerStashStore::load_with(&storage, actor_a).is_empty());
    assert!(FileDraftStore::load_with(&storage, actor_a).is_empty());
    assert!(storage.get(&key_launch_prefs(actor_a)).is_none());
    assert!(load_push_device_id_with(&storage, actor_a).is_none());

    assert!(!ComposerDraftStore::load_with(&storage, actor_b).is_empty());
    assert!(!ComposerStashStore::load_with(&storage, actor_b).is_empty());
    assert!(!FileDraftStore::load_with(&storage, actor_b).is_empty());
    assert!(storage.get(&key_launch_prefs(actor_b)).is_some());
    assert_eq!(load_push_device_id_with(&storage, actor_b), Some(dev_id));
}
