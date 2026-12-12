use std::future::Future;
use tokio::sync::watch;

pub(crate) async fn poll_when_active<F: Future>(
    next: F,
    mut suspended: watch::Receiver<bool>,
) -> F::Output {
    tokio::pin!(next);
    loop {
        if *suspended.borrow_and_update() {
            if suspended.changed().await.is_err() {
                return next.await;
            }
            continue;
        }
        tokio::select! {
            biased;
            changed = suspended.changed() => {
                if changed.is_err() { return next.await; }
            }
            event = &mut next => return event,
        }
    }
}
