use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::futures::OwnedNotified;
use tokio::sync::mpsc::OwnedPermit;
use tokio::sync::{Notify, mpsc};

use crate::{TunnelFrame, TunnelFrameKind, TunnelProtocol};

pub const MAX_CHUNK_BYTES: usize = 64 * 1024;
pub const INITIAL_STREAM_WINDOW: u32 = 512 * 1024;
pub const MAX_STREAM_WINDOW: i64 = 2 * 1024 * 1024;
pub const WINDOW_REFILL_THRESHOLD: u32 = 128 * 1024;
pub const MAX_CONCURRENT_STREAMS: usize = 512;
pub const PER_STREAM_QUEUE_CAPACITY: usize = 128;

type ReserveFuture = Pin<
    Box<dyn Future<Output = Result<OwnedPermit<TunnelFrame>, mpsc::error::SendError<()>>> + Send>,
>;

/// Duplex byte stream backed by multiplexed `TunnelFrame`s with persistent flow-control wakers.
pub struct TunnelStreamIo {
    stream_id: u64,
    session_id: String,
    protocol: TunnelProtocol,
    outgoing: mpsc::Sender<TunnelFrame>,
    incoming: mpsc::Receiver<Vec<u8>>,
    read_buf: Vec<u8>,
    read_offset: usize,
    consumed_since_update: u32,
    send_window: Arc<AtomicI64>,
    window_notify: Arc<Notify>,
    peer_closed: Arc<AtomicBool>,
    window_waiter: Option<Pin<Box<OwnedNotified>>>,
    pending_reserve: Option<ReserveFuture>,
    write_shutdown: bool,
    closed: bool,
}

impl TunnelStreamIo {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        stream_id: u64,
        session_id: String,
        protocol: TunnelProtocol,
        outgoing: mpsc::Sender<TunnelFrame>,
        incoming: mpsc::Receiver<Vec<u8>>,
        send_window: Arc<AtomicI64>,
        window_notify: Arc<Notify>,
        peer_closed: Arc<AtomicBool>,
    ) -> Self {
        Self {
            stream_id,
            session_id,
            protocol,
            outgoing,
            incoming,
            read_buf: Vec::new(),
            read_offset: 0,
            consumed_since_update: 0,
            send_window,
            window_notify,
            peer_closed,
            window_waiter: None,
            pending_reserve: None,
            write_shutdown: false,
            closed: false,
        }
    }

    fn flush_window_update(&mut self) {
        if self.consumed_since_update >= WINDOW_REFILL_THRESHOLD {
            let delta = self.consumed_since_update;
            let frame = TunnelFrame {
                stream_id: self.stream_id,
                session_id: self.session_id.clone(),
                kind: TunnelFrameKind::WindowUpdate,
                protocol: self.protocol,
                target_host: String::new(),
                target_port: 0,
                window_delta: delta,
                error_message: String::new(),
                payload: Vec::new(),
            };
            // Only clear credited bytes once try_send actually succeeds.
            if self.outgoing.try_send(frame).is_ok() {
                self.consumed_since_update = 0;
            }
        }
    }

    fn poll_reserve(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<OwnedPermit<TunnelFrame>>> {
        if self.pending_reserve.is_none() {
            if let Ok(permit) = self.outgoing.clone().try_reserve_owned() {
                return Poll::Ready(Ok(permit));
            }
            self.pending_reserve = Some(Box::pin(self.outgoing.clone().reserve_owned()));
        }
        let fut = self.pending_reserve.as_mut().expect("reserve future set");
        match fut.as_mut().poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(permit)) => {
                self.pending_reserve = None;
                Poll::Ready(Ok(permit))
            }
            Poll::Ready(Err(_)) => {
                self.pending_reserve = None;
                self.closed = true;
                Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "tunnel outgoing channel closed",
                )))
            }
        }
    }
}

impl Drop for TunnelStreamIo {
    fn drop(&mut self) {
        if !self.closed && !self.peer_closed.load(Ordering::Acquire) {
            let _ = self.outgoing.try_send(TunnelFrame {
                stream_id: self.stream_id,
                session_id: self.session_id.clone(),
                kind: TunnelFrameKind::Close,
                protocol: self.protocol,
                target_host: String::new(),
                target_port: 0,
                window_delta: 0,
                error_message: String::new(),
                payload: Vec::new(),
            });
        }
    }
}

impl AsyncRead for TunnelStreamIo {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        this.flush_window_update();
        loop {
            if this.read_offset < this.read_buf.len() {
                let avail = &this.read_buf[this.read_offset..];
                let take = avail.len().min(buf.remaining());
                buf.put_slice(&avail[..take]);
                this.read_offset += take;
                if this.read_offset >= this.read_buf.len() {
                    this.read_buf.clear();
                    this.read_offset = 0;
                }
                this.consumed_since_update = this
                    .consumed_since_update
                    .saturating_add(u32::try_from(take).unwrap_or(u32::MAX));
                this.flush_window_update();
                return Poll::Ready(Ok(()));
            }
            match this.incoming.poll_recv(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Ready(Some(chunk)) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    this.read_buf = chunk;
                    this.read_offset = 0;
                }
            }
        }
    }
}

impl AsyncWrite for TunnelStreamIo {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        this.flush_window_update();
        if this.closed || this.write_shutdown || this.peer_closed.load(Ordering::Acquire) {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "tunnel stream closed",
            )));
        }
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }

        // Wait on persistent OwnedNotified waker when send_window <= 0 (zero lost wakeups).
        loop {
            if this.peer_closed.load(Ordering::Acquire) {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "tunnel stream reset by peer",
                )));
            }
            if this.send_window.load(Ordering::Acquire) > 0 {
                this.window_waiter = None;
                break;
            }
            if this.window_waiter.is_none() {
                this.window_waiter =
                    Some(Box::pin(Arc::clone(&this.window_notify).notified_owned()));
            }
            let waiter = this.window_waiter.as_mut().expect("waiter set");
            match waiter.as_mut().poll(cx) {
                Poll::Ready(()) => {
                    this.window_waiter = None;
                }
                Poll::Pending => {
                    if this.send_window.load(Ordering::Acquire) > 0
                        || this.peer_closed.load(Ordering::Acquire)
                    {
                        this.window_waiter = None;
                        continue;
                    }
                    return Poll::Pending;
                }
            }
        }

        let permit = match this.poll_reserve(cx) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(Err(err)) => return Poll::Ready(Err(err)),
            Poll::Ready(Ok(p)) => p,
        };
        let avail = this.send_window.load(Ordering::Acquire);
        if avail <= 0 {
            return Poll::Pending;
        }
        let allowed = usize::try_from(avail).unwrap_or(MAX_CHUNK_BYTES);
        let take = buf.len().min(MAX_CHUNK_BYTES).min(allowed);
        permit.send(TunnelFrame {
            stream_id: this.stream_id,
            session_id: this.session_id.clone(),
            kind: TunnelFrameKind::Data,
            protocol: this.protocol,
            target_host: String::new(),
            target_port: 0,
            window_delta: 0,
            error_message: String::new(),
            payload: buf[..take].to_vec(),
        });
        this.send_window
            .fetch_sub(i64::try_from(take).unwrap_or(i64::MAX), Ordering::AcqRel);
        Poll::Ready(Ok(take))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().flush_window_update();
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.write_shutdown || this.closed || this.peer_closed.load(Ordering::Acquire) {
            return Poll::Ready(Ok(()));
        }
        let permit = match this.poll_reserve(cx) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(Err(_)) => {
                this.write_shutdown = true;
                return Poll::Ready(Ok(()));
            }
            Poll::Ready(Ok(p)) => p,
        };
        this.write_shutdown = true;
        // Half-close write side with Fin so peer can finish sending its response.
        permit.send(TunnelFrame {
            stream_id: this.stream_id,
            session_id: this.session_id.clone(),
            kind: TunnelFrameKind::Fin,
            protocol: this.protocol,
            target_host: String::new(),
            target_port: 0,
            window_delta: 0,
            error_message: String::new(),
            payload: Vec::new(),
        });
        Poll::Ready(Ok(()))
    }
}

/// Shared state for one active multiplexed stream inside a mux table.
pub struct MuxStreamEntry {
    pub session_id: String,
    pub data_tx: Option<mpsc::Sender<Vec<u8>>>,
    pub send_window: Arc<AtomicI64>,
    pub window_notify: Arc<Notify>,
    pub peer_closed: Arc<AtomicBool>,
}

impl MuxStreamEntry {
    /// Applies a bounded window credit update capped at `MAX_STREAM_WINDOW`.
    pub fn add_send_window(&self, delta: u32) {
        let inc = i64::from(delta).min(MAX_STREAM_WINDOW);
        let _ = self
            .send_window
            .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                Some(cur.saturating_add(inc).min(MAX_STREAM_WINDOW))
            });
        self.window_notify.notify_waiters();
    }

    /// Marks the stream reset by peer and wakes any blocked writer immediately.
    pub fn mark_peer_closed(&mut self) {
        self.data_tx = None;
        self.peer_closed.store(true, Ordering::Release);
        self.window_notify.notify_waiters();
    }
}
