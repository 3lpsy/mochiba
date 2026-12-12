use super::poll_when_active;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[tokio::test]
async fn partially_consumed_event_is_retained_without_polling_while_suspended() {
    let (suspended, receiver) = tokio::sync::watch::channel(false);
    let (consumed, started) = tokio::sync::oneshot::channel();
    let (rest, blocked) = tokio::sync::oneshot::channel();
    let reads = Arc::new(AtomicUsize::new(0));
    let count = reads.clone();
    let task = tokio::spawn(poll_when_active(
        async move {
            count.fetch_add(1, Ordering::SeqCst);
            let prefix = "partial frame";
            consumed.send(()).unwrap();
            let suffix = blocked.await.unwrap();
            count.fetch_add(1, Ordering::SeqCst);
            format!("{prefix}{suffix}")
        },
        receiver,
    ));
    started.await.unwrap();
    suspended.send_replace(true);
    tokio::task::yield_now().await;
    rest.send(" complete").unwrap();
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    assert!(!task.is_finished());
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    suspended.send_replace(false);
    assert_eq!(task.await.unwrap(), "partial frame complete");
    assert_eq!(reads.load(Ordering::SeqCst), 2);
}
