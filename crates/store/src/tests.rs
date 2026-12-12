use serde_json::{Value, json};

use crate::{Change, SqliteJournal, Store, StoreError};

fn change(id: &str, revision: Option<u64>, value: Option<Value>) -> Change {
    Change {
        kind: "profiles".into(),
        id: id.into(),
        expected_revision: revision,
        value,
    }
}

#[tokio::test]
async fn mutations_require_exact_revisions_and_tombstones_prevent_aba() {
    let store = Store::connect("sqlite::memory:").await.unwrap();
    let first = store
        .apply(vec![change("a", None, Some(json!({"enabled":true})))])
        .await
        .unwrap();
    assert_eq!(first[0].revision, Some(1));
    assert_eq!(
        store.apply(vec![change("a", None, Some(json!({})))]).await,
        Err(StoreError::Conflict)
    );
    assert_eq!(
        store
            .apply(vec![change("a", Some(2), Some(json!({})))])
            .await,
        Err(StoreError::Conflict)
    );
    assert_eq!(
        store
            .apply(vec![change("a", Some(1), Some(json!({"enabled":false})))])
            .await
            .unwrap()[0]
            .revision,
        Some(2)
    );
    assert_eq!(
        store.apply(vec![change("a", Some(2), None)]).await.unwrap()[0].revision,
        None
    );
    assert!(store.get("profiles", "a").await.unwrap().is_none());
    let profiles = store.list("profiles", 10).await.unwrap();
    assert!(profiles.is_empty(), "not empty: {profiles:?}");
    assert_eq!(
        store
            .apply(vec![change("a", None, Some(Value::Null))])
            .await
            .unwrap()[0]
            .revision,
        Some(4)
    );
    assert_eq!(
        store
            .apply(vec![change("a", Some(1), Some(json!({"stale":true})))])
            .await,
        Err(StoreError::Conflict)
    );
    assert_eq!(
        store.get("profiles", "a").await.unwrap().unwrap().value,
        Value::Null
    );
}

#[tokio::test]
async fn conflict_rolls_back_the_entire_batch_and_deleted_body_is_erased() {
    use gatehouse_orm::document;
    use sea_orm::EntityTrait;
    let store = Store::connect("sqlite::memory:").await.unwrap();
    store
        .apply(vec![change("a", None, Some(json!({"private":"payload"})))])
        .await
        .unwrap();
    assert_eq!(
        store
            .apply(vec![
                change("b", None, Some(json!({"new":true}))),
                change("a", Some(9), None),
            ])
            .await,
        Err(StoreError::Conflict)
    );
    assert!(store.get("profiles", "b").await.unwrap().is_none());
    assert_eq!(
        store.get("profiles", "a").await.unwrap().unwrap().revision,
        1
    );
    store.apply(vec![change("a", Some(1), None)]).await.unwrap();
    let tombstone = document::Entity::find_by_id(("profiles".to_owned(), "a".to_owned()))
        .one(&store.database)
        .await
        .unwrap()
        .unwrap();
    assert!(tombstone.is_deleted);
    assert_eq!(tombstone.body, Value::Null);
}

#[tokio::test]
async fn file_database_reopens_and_independent_connections_enforce_occ() {
    let temporary = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", temporary.path().join("store.db").display());
    let store = Store::connect(&url).await.unwrap();
    store
        .apply(vec![change("a", None, Some(json!({"v":1})))])
        .await
        .unwrap();
    drop(store);
    let first = Store::connect(&url).await.unwrap();
    let second = Store::connect(&url).await.unwrap();
    assert_eq!(
        first.get("profiles", "a").await.unwrap().unwrap().revision,
        1
    );
    let (left, right) = tokio::join!(
        first.apply(vec![change("a", Some(1), Some(json!({"v":"left"})))]),
        second.apply(vec![change("a", Some(1), Some(json!({"v":"right"})))]),
    );
    assert!(matches!(
        (&left, &right),
        (Ok(_), Err(StoreError::Conflict)) | (Err(StoreError::Conflict), Ok(_))
    ));
    assert_eq!(
        first.get("profiles", "a").await.unwrap().unwrap().revision,
        2
    );
    let (left, right) = tokio::join!(
        first.apply(vec![change("same", None, Some(json!({"v":"left"})))]),
        second.apply(vec![change("same", None, Some(json!({"v":"right"})))]),
    );
    assert!(
        matches!(
            (&left, &right),
            (Ok(_), Err(StoreError::Conflict)) | (Err(StoreError::Conflict), Ok(_))
        ),
        "{left:?} {right:?}"
    );
}

#[tokio::test]
async fn pages_are_bounded_and_plain_listing_never_silently_truncates() {
    let store = Store::connect("sqlite::memory:").await.unwrap();
    store
        .apply(
            ["c", "a", "b"]
                .into_iter()
                .map(|id| change(id, None, Some(json!({}))))
                .collect(),
        )
        .await
        .unwrap();
    assert!(matches!(
        store.list("profiles", 2).await,
        Err(StoreError::Invalid(_))
    ));
    let first = store.list_page("profiles", None, 2).await.unwrap();
    assert_eq!(
        first
            .documents
            .iter()
            .map(|doc| doc.id.as_str())
            .collect::<Vec<_>>(),
        ["a", "b"]
    );
    let second = store
        .list_page("profiles", first.next.as_deref(), 2)
        .await
        .unwrap();
    assert_eq!(second.documents[0].id, "c");
    assert!(second.next.is_none());
    let sessions = store.list("sessions", 1).await.unwrap();
    assert!(sessions.is_empty(), "not empty: {sessions:?}");
}

#[tokio::test]
async fn validation_rejects_invalid_keys_limits_and_batches_before_mutation() {
    let store = Store::connect("sqlite::memory:").await.unwrap();
    for changes in [
        vec![],
        vec![change("../escape", None, Some(json!({})))],
        vec![change("a", None, None)],
        vec![change("a", Some(0), Some(json!({})))],
        vec![change("a", Some(u64::MAX), Some(json!({})))],
        vec![
            change("a", None, Some(json!({}))),
            change("a", None, Some(json!({}))),
        ],
        vec![change(
            "a",
            None,
            Some(Value::String("x".repeat(crate::MAX_DOCUMENT_BYTES))),
        )],
    ] {
        assert!(matches!(
            store.apply(changes).await,
            Err(StoreError::Invalid(_))
        ));
    }
    assert!(store.get("Profiles", "a").await.is_err());
    assert!(store.list("profiles", 0).await.is_err());
    assert!(
        store
            .list_page("profiles", Some("../cursor"), 2)
            .await
            .is_err()
    );
    let profiles = store.list("profiles", 10).await.unwrap();
    assert!(profiles.is_empty(), "not empty: {profiles:?}");
    let mut value = Value::Null;
    for _ in 0..66 {
        value = json!([value]);
    }
    assert!(
        store
            .apply(vec![change("nested", None, Some(value))])
            .await
            .is_err()
    );
}

#[test]
fn change_json_distinguishes_null_documents_from_deletion() {
    for value in [None, Some(Value::Null), Some(json!({"x":1}))] {
        let original = change("a", Some(1), value);
        let decoded: Change =
            serde_json::from_value(serde_json::to_value(&original).unwrap()).unwrap();
        assert_eq!(original, decoded);
    }
}

#[tokio::test]
async fn prefix_pages_treat_underscores_literally_and_preserve_case() {
    let store = Store::connect("sqlite::memory:").await.unwrap();
    store
        .apply(
            ["a_1", "a_2", "aX3", "A_4", "b_1"]
                .into_iter()
                .map(|id| change(id, None, Some(json!({}))))
                .collect(),
        )
        .await
        .unwrap();
    let first = store.list_prefix("profiles", "a_", None, 1).await.unwrap();
    assert_eq!(first.documents[0].id, "a_1");
    let second = store
        .list_prefix("profiles", "a_", first.next.as_deref(), 1)
        .await
        .unwrap();
    assert_eq!(second.documents[0].id, "a_2");
    assert!(second.next.is_none());
}

#[tokio::test]
async fn page_byte_budget_splits_large_documents_without_omission() {
    let store = Store::connect("sqlite::memory:").await.unwrap();
    let value = Value::String("x".repeat(crate::MAX_DOCUMENT_BYTES - 2));
    let changes = (0..8)
        .map(|index| change(&format!("a{index}"), None, Some(value.clone())))
        .collect();
    store.apply(changes).await.unwrap();
    store
        .apply(vec![change("a8", None, Some(value))])
        .await
        .unwrap();
    let first = store.list_page("profiles", None, 1000).await.unwrap();
    assert_eq!(first.documents.len(), 8);
    assert_eq!(first.next.as_deref(), Some("a7"));
    let second = store
        .list_page("profiles", first.next.as_deref(), 1000)
        .await
        .unwrap();
    assert_eq!(second.documents[0].id, "a8");
    assert!(second.next.is_none());
}

#[tokio::test]
async fn search_joins_only_owned_transcript_text_and_finds_streamed_phrases() {
    let owner = gatehouse_wire::ActorId::new();
    let peer = gatehouse_wire::ActorId::new();
    let id = gatehouse_wire::SessionId::new();
    let other = gatehouse_wire::SessionId::new();
    let turn = gatehouse_wire::TurnId::new();
    let store = Store::connect("sqlite::memory:").await.unwrap();
    let entry = |kind: &str, id: String, body: serde_json::Value| Change {
        kind: kind.into(),
        id,
        expected_revision: None,
        value: Some(body),
    };
    store.apply(vec![
        entry("sessions",id.to_string(),serde_json::json!({"owner_id":owner})),
        entry("sessions",other.to_string(),serde_json::json!({"owner_id":peer})),
        entry("session_messages",format!("{other}-0001"),serde_json::json!({"session_id":other,"message":{"text":"peer-only phrase"}})),
        entry("session_events",format!("{id}-0001"),serde_json::json!({"session_id":id,"event":{"type":"text_delta","turn_id":turn,"text":"Check the build "}})),
        entry("session_events",format!("{id}-0002"),serde_json::json!({"session_id":id,"event":{"type":"text_delta","turn_id":turn,"text":"artifact please"}})),
        entry("session_events",format!("{id}-0003"),serde_json::json!({"session_id":id,"event":{"type":"reasoning_delta","turn_id":turn,"text":"hidden words"}})),
    ]).await.unwrap();
    let hits = store
        .search_threads(owner, "build artifact", None)
        .await
        .unwrap();
    assert_eq!(hits.hits.len(), 1);
    assert_eq!(hits.hits[0].session_id, id);
    for q in ["peer-only", "hidden words"] {
        assert_eq!(
            store.search_threads(owner, q, None).await.unwrap().hits,
            Vec::new()
        );
    }
}

#[tokio::test]
async fn a_failed_connect_names_its_cause_without_the_url_credentials() {
    let directory = tempfile::tempdir().unwrap();
    let url = format!(
        "sqlite://{}/absent/store.db?mode=rw",
        directory.path().display()
    );
    let Err(StoreError::Connect(failure)) = Store::connect(&url).await else {
        panic!("a database in a missing directory opened");
    };
    assert_eq!(failure.class, "connection");
    assert_ne!(failure.message, "");

    let url = "postgres://gatehouse:hunter2-value@database.example:5432/gatehouse";
    let quoted = format!("error connecting to {url}: refused by postgres://other:secret@host/db");
    let message = crate::failure::redact_credentials(&quoted, url);
    assert!(!message.contains("hunter2-value") && !message.contains("secret"));
    assert!(message.contains("refused by postgres://[redacted]@host/db"));
}

async fn journal_mode(store: &Store) -> String {
    use sea_orm::{ConnectionTrait, DbBackend, Statement};
    store
        .database
        .query_one(Statement::from_string(
            DbBackend::Sqlite,
            "PRAGMA journal_mode",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get_by_index(0)
        .unwrap()
}

#[tokio::test]
async fn the_journal_follows_the_option_at_every_open() {
    let directory = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}/store.db?mode=rwc", directory.path().display());
    let store = Store::connect(&url).await.unwrap();
    assert_eq!(journal_mode(&store).await, "delete");
    store.database.clone().close().await.unwrap();

    let store = Store::connect_with(&url, SqliteJournal::Wal).await.unwrap();
    assert_eq!(journal_mode(&store).await, "wal");
    store
        .apply(vec![change("a", None, Some(json!({"n":1})))])
        .await
        .unwrap();
    // A second pooled connection reads while the first holds a write open.
    let (read, write) = tokio::join!(
        store.get("profiles", "a"),
        store.apply(vec![change("b", None, Some(json!({"n":2})))])
    );
    assert!(read.unwrap().is_some());
    write.unwrap();
    store.database.clone().close().await.unwrap();

    // WAL is stored in the file; turning the option off converts it back and keeps the rows.
    let store = Store::connect(&url).await.unwrap();
    assert_eq!(journal_mode(&store).await, "delete");
    assert!(store.get("profiles", "b").await.unwrap().is_some());
}

#[tokio::test]
async fn a_copy_is_a_whole_database_under_either_journal() {
    for journal in [SqliteJournal::Rollback, SqliteJournal::Wal] {
        let directory = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}/store.db?mode=rwc", directory.path().display());
        let store = Store::connect_with(&url, journal).await.unwrap();
        store
            .apply(vec![change("a", None, Some(json!({"kept":true})))])
            .await
            .unwrap();
        let target = directory.path().join("copy.db");
        store.copy_into(&target).await.unwrap();
        // Written after the copy: the copy must not see it, and needs no side file to open.
        store
            .apply(vec![change("later", None, Some(json!({})))])
            .await
            .unwrap();
        for side in ["copy.db-wal", "copy.db-journal"] {
            assert!(!directory.path().join(side).exists(), "{side}");
        }
        let copy = Store::connect(&format!("sqlite://{}?mode=rw", target.display()))
            .await
            .unwrap();
        assert_eq!(
            copy.get("profiles", "a").await.unwrap().unwrap().value,
            json!({"kept":true})
        );
        assert!(copy.get("profiles", "later").await.unwrap().is_none());

        // SQLite refuses to overwrite a database, and a relative path never reaches it.
        assert!(matches!(
            store.copy_into(&target).await,
            Err(StoreError::Copy(_))
        ));
        assert_eq!(
            store.copy_into(std::path::Path::new("copy.db")).await,
            Err(StoreError::Invalid(
                "the copy path must be absolute and UTF-8"
            ))
        );
    }
}
