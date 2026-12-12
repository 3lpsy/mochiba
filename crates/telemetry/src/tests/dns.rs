use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

use super::*;
use crate::executor::Executor;

#[test]
fn cancelled_lookups_keep_capacity_until_the_blocking_resolver_finishes() {
    let executor = Executor::new().unwrap();
    let resolver = Resolver::default();
    let (release, released) = mpsc::channel();
    let (finished, completion) = mpsc::sync_channel(1);
    let second_lookup = Arc::new(AtomicBool::new(false));
    executor.block_on(async {
        let first = resolver.lookup(move || {
            let _ = released.recv();
            let _ = finished.send(());
            Err(io::Error::other("controlled resolver failure"))
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(30), first)
                .await
                .is_err()
        );
        assert_eq!(resolver.0.available_permits(), 0);
        let called = second_lookup.clone();
        let second = resolver.lookup(move || {
            called.store(true, Ordering::Release);
            Err(io::Error::other("unexpected queued lookup"))
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(30), second)
                .await
                .is_err()
        );
        assert!(!second_lookup.load(Ordering::Acquire));
    });
    let _ = release.send(());
    completion.recv_timeout(Duration::from_secs(1)).unwrap();
}
