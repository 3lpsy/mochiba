use crate::{RelayError, RelayPermit};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::watch,
    time::Instant,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelayUsage {
    pub sent_bytes: u64,
    pub received_bytes: u64,
}

impl RelayPermit {
    /// Own both sockets so cancellation, expiry and failure close them without replaying bytes.
    pub async fn relay<L, R>(mut self, left: L, right: R) -> Result<RelayUsage, RelayError>
    where
        L: AsyncRead + AsyncWrite + Unpin,
        R: AsyncRead + AsyncWrite + Unpin,
    {
        if *self.revoked.borrow() {
            return Err(RelayError::Revoked);
        }
        if self.deadline <= Instant::now() {
            return Err(RelayError::Expired);
        }
        let (read_left, write_left) = tokio::io::split(left);
        let (read_right, write_right) = tokio::io::split(right);
        let bytes = AtomicU64::new(0);
        let (progress, receiver) = watch::channel(Instant::now());
        let directions = async {
            let (sent_bytes, received_bytes) = tokio::try_join!(
                pump(read_left, write_right, &bytes, &progress, self.limits),
                pump(read_right, write_left, &bytes, &progress, self.limits)
            )?;
            Ok(RelayUsage {
                sent_bytes,
                received_bytes,
            })
        };
        tokio::select! {
            result = directions => result,
            _ = self.revoked.changed() => Err(RelayError::Revoked),
            () = tokio::time::sleep_until(self.deadline) => Err(RelayError::Expired),
            () = idle(receiver, Duration::from_millis(u64::from(self.limits.idle_timeout_ms))) => Err(RelayError::Idle),
        }
    }
}

async fn pump<R, W>(
    mut read: R,
    mut write: W,
    budget: &AtomicU64,
    progress: &watch::Sender<Instant>,
    limits: crate::RelayLimits,
) -> Result<u64, RelayError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buffer = vec![0_u8; 32 * 1024];
    let mut copied = 0;
    let write_timeout = Duration::from_millis(u64::from(limits.write_timeout_ms));
    loop {
        let count = read.read(&mut buffer).await.map_err(RelayError::Io)?;
        if count == 0 {
            tokio::time::timeout(write_timeout, write.shutdown())
                .await
                .map_err(|_| RelayError::WriteTimeout)?
                .map_err(RelayError::Io)?;
            return Ok(copied);
        }
        #[allow(deprecated, reason = "Preserve the workspace Rust 1.92 minimum.")]
        budget
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(count as u64)
                    .filter(|next| *next <= limits.max_bytes)
            })
            .map_err(|_| RelayError::ByteLimit)?;
        tokio::time::timeout(write_timeout, write.write_all(&buffer[..count]))
            .await
            .map_err(|_| RelayError::WriteTimeout)?
            .map_err(RelayError::Io)?;
        copied += count as u64;
        progress.send_replace(Instant::now());
        tokio::task::yield_now().await;
    }
}

async fn idle(mut progress: watch::Receiver<Instant>, timeout: Duration) {
    loop {
        let deadline = *progress.borrow_and_update() + timeout;
        tokio::select! {
            () = tokio::time::sleep_until(deadline) => return,
            changed = progress.changed() => if changed.is_err() {return;},
        }
    }
}
