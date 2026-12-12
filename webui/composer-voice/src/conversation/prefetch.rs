use gatehouse_webui_api::VoiceAudio;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

#[derive(Default)]
struct WaiterState {
    result: Option<Result<VoiceAudio, ()>>,
    waker: Option<Waker>,
    is_canceled: bool,
}

/// One-shot single-threaded handle awaited by `SpeakChunk` while a prefetch is in flight.
pub(super) struct ChunkFuture(Rc<RefCell<WaiterState>>);

impl Future for ChunkFuture {
    type Output = Option<Result<VoiceAudio, ()>>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut state = self.0.borrow_mut();
        if let Some(result) = state.result.take() {
            return Poll::Ready(Some(result));
        }
        if state.is_canceled {
            return Poll::Ready(None);
        }
        state.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

#[cfg(test)]
impl ChunkFuture {
    pub(super) fn try_take(&self) -> Option<Result<VoiceAudio, ()>> {
        self.0.borrow_mut().result.take()
    }
}

struct ChunkWaiter(Rc<RefCell<WaiterState>>);

impl ChunkWaiter {
    fn channel() -> (Self, ChunkFuture) {
        let state = Rc::new(RefCell::new(WaiterState::default()));
        (Self(state.clone()), ChunkFuture(state))
    }

    fn resolve(self, result: Result<VoiceAudio, ()>) {
        let waker = {
            let mut state = self.0.borrow_mut();
            state.result = Some(result);
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl Drop for ChunkWaiter {
    fn drop(&mut self) {
        let waker = {
            let mut state = self.0.borrow_mut();
            if state.result.is_some() {
                return;
            }
            state.is_canceled = true;
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

enum PrefetchEntry {
    Pending(Vec<ChunkWaiter>),
    Ready(VoiceAudio),
}

pub(super) enum ChunkLookup {
    Ready(VoiceAudio),
    AwaitPending(ChunkFuture),
    FetchNow(ChunkFuture),
}

/// Coalesces in-flight TTS prefetches with playback requests so at most 2 TTS calls run at once.
#[derive(Default)]
pub(super) struct PrefetchCache {
    slots: BTreeMap<(u64, usize), PrefetchEntry>,
}

impl PrefetchCache {
    pub(super) fn prune_other_generations(&mut self, playback_gen: u64) {
        self.slots.retain(|&(gen_id, _), _| gen_id == playback_gen);
    }

    pub(super) fn clear(&mut self) {
        self.slots.clear();
    }

    /// Reserves a prefetch slot if not already pending or ready; returns `true` if caller must fetch.
    pub(super) fn begin_prefetch(&mut self, playback_gen: u64, index: usize) -> bool {
        self.prune_other_generations(playback_gen);
        let key = (playback_gen, index);
        if self.slots.contains_key(&key) {
            return false;
        }
        self.slots.insert(key, PrefetchEntry::Pending(Vec::new()));
        true
    }

    /// Consumes cached audio, joins an in-flight prefetch, or reserves a single fetch slot.
    pub(super) fn request_chunk(&mut self, playback_gen: u64, index: usize) -> ChunkLookup {
        self.prune_other_generations(playback_gen);
        let key = (playback_gen, index);
        match self.slots.get_mut(&key) {
            Some(PrefetchEntry::Ready(_)) => match self.slots.remove(&key) {
                Some(PrefetchEntry::Ready(audio)) => ChunkLookup::Ready(audio),
                _ => unreachable!(),
            },
            Some(PrefetchEntry::Pending(waiters)) => {
                let (tx, rx) = ChunkWaiter::channel();
                waiters.push(tx);
                ChunkLookup::AwaitPending(rx)
            }
            None => {
                let (tx, rx) = ChunkWaiter::channel();
                self.slots.insert(key, PrefetchEntry::Pending(vec![tx]));
                ChunkLookup::FetchNow(rx)
            }
        }
    }

    /// Delivers a completed TTS fetch to waiting playback callers or caches it for next chunk.
    pub(super) fn complete_fetch(
        &mut self,
        playback_gen: u64,
        index: usize,
        is_current_gen: bool,
        result: Result<VoiceAudio, ()>,
    ) {
        let key = (playback_gen, index);
        if !is_current_gen {
            self.slots.remove(&key);
            return;
        }
        match self.slots.remove(&key) {
            Some(PrefetchEntry::Pending(waiters)) => {
                if waiters.is_empty() {
                    if let Ok(audio) = result {
                        self.slots.insert(key, PrefetchEntry::Ready(audio));
                    }
                } else {
                    for waiter in waiters {
                        waiter.resolve(result.clone());
                    }
                }
            }
            Some(PrefetchEntry::Ready(existing)) => {
                self.slots.insert(key, PrefetchEntry::Ready(existing));
            }
            None => {}
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.slots.len()
    }
}
