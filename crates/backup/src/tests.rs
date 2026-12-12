use std::{os::unix::fs::PermissionsExt, path::Path, time::Duration};

use gatehouse_store::{Change, SqliteJournal, Store};
use serde_json::json;

use crate::{BACKUPS_DIR, Backup, BackupError, COPY_FILE, PRE_RESEAL_FILE, write_once};

async fn store(directory: &Path, journal: SqliteJournal) -> Store {
    let url = format!("sqlite://{}/gatehouse.db?mode=rwc", directory.display());
    Store::connect_with(&url, journal).await.unwrap()
}

async fn put(store: &Store, id: &str) {
    let change = Change {
        kind: "profiles".into(),
        id: id.into(),
        expected_revision: None,
        value: Some(json!({})),
    };
    store.apply(vec![change]).await.unwrap();
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

#[tokio::test]
async fn each_write_replaces_one_private_whole_copy() {
    for journal in [SqliteJournal::Rollback, SqliteJournal::Wal] {
        let data = tempfile::tempdir().unwrap();
        let live = store(data.path(), journal).await;
        put(&live, "first").await;
        let backup = Backup::new(live.clone(), data.path(), 3600).unwrap();
        assert_eq!(backup.due_in(), Duration::ZERO);
        assert!(backup.write().await.unwrap() > 0);
        put(&live, "second").await;
        backup.write().await.unwrap();

        let directory = data.path().join(BACKUPS_DIR);
        let copy = directory.join(COPY_FILE);
        assert_eq!((mode(&directory), mode(&copy)), (0o700, 0o600));
        let names: Vec<_> = std::fs::read_dir(&directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, [COPY_FILE], "side files or a partial were left");
        assert!(backup.due_in() > Duration::from_secs(3500));

        let restored = Store::connect(&format!("sqlite://{}?mode=rw", copy.display()))
            .await
            .unwrap();
        for id in ["first", "second"] {
            assert!(restored.get("profiles", id).await.unwrap().is_some());
        }
    }
}

#[tokio::test]
async fn a_reachable_directory_is_refused_and_the_last_copy_survives_a_failure() {
    let data = tempfile::tempdir().unwrap();
    let live = store(data.path(), SqliteJournal::Rollback).await;
    let backup = Backup::new(live.clone(), data.path(), 60).unwrap();
    backup.write().await.unwrap();
    let directory = data.path().join(BACKUPS_DIR);
    let before = std::fs::read(directory.join(COPY_FILE)).unwrap();

    put(&live, "later").await;
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o750)).unwrap();
    assert!(matches!(backup.write().await, Err(BackupError::File(_))));
    assert_eq!(std::fs::read(directory.join(COPY_FILE)).unwrap(), before);

    for (interval, dir) in [(59, data.path()), (2_592_001, data.path())] {
        assert!(matches!(
            Backup::new(live.clone(), dir, interval),
            Err(BackupError::Interval { .. })
        ));
    }
    assert_eq!(
        Backup::new(live, Path::new("data"), 60).err(),
        Some(BackupError::DataDir)
    );
}

#[tokio::test]
async fn run_writes_when_due_and_stops_with_the_server() {
    let data = tempfile::tempdir().unwrap();
    let live = store(data.path(), SqliteJournal::Rollback).await;
    let backup = Backup::new(live, data.path(), 3600).unwrap();
    let copy = backup.path();
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(backup.run(stopped));
    tokio::time::timeout(Duration::from_secs(20), async {
        while !copy.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the first copy was not written at start");
    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(20), task)
        .await
        .expect("the copy task ignored the stop")
        .unwrap();
}

#[tokio::test]
async fn a_one_time_copy_is_written_once_and_never_replaced() {
    let data = tempfile::tempdir().unwrap();
    let live = store(data.path(), SqliteJournal::Wal).await;
    put(&live, "before").await;
    let directory = data.path().join(BACKUPS_DIR);
    std::fs::create_dir(&directory).unwrap();
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o750)).unwrap();
    assert!(matches!(
        write_once(&live, data.path(), PRE_RESEAL_FILE).await,
        Err(BackupError::File(_))
    ));
    assert!(!directory.join(PRE_RESEAL_FILE).exists());

    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    let written = write_once(&live, data.path(), PRE_RESEAL_FILE)
        .await
        .unwrap();
    assert!(written.is_some_and(|bytes| bytes > 0));
    let copy = directory.join(PRE_RESEAL_FILE);
    assert_eq!(mode(&copy), 0o600);
    let first = std::fs::read(&copy).unwrap();
    put(&live, "after").await;
    assert_eq!(
        write_once(&live, data.path(), PRE_RESEAL_FILE)
            .await
            .unwrap(),
        None
    );
    assert_eq!(std::fs::read(&copy).unwrap(), first);
    let names: Vec<_> = std::fs::read_dir(&directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, [PRE_RESEAL_FILE], "a partial was left");
}
