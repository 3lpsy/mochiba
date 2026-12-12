//! Browser `EventSource` wrapper with bounded buffering, explicit close on error, and RAII cleanup.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use futures_util::Stream;
use wasm_bindgen::{JsCast as _, closure::Closure};

use super::SseFrame;
use crate::ApiError;

const MAX_QUEUE_FRAMES: usize = 512;

struct QueueState {
    frames: VecDeque<SseFrame>,
    is_closed: bool,
    has_overflow_resync: bool,
    waker: Option<Waker>,
}

impl QueueState {
    fn push_event(&mut self, name: String, data: String) {
        if self.is_closed {
            return;
        }
        if self.frames.len() >= MAX_QUEUE_FRAMES {
            if !self.has_overflow_resync {
                self.frames.retain(|frame| matches!(frame, SseFrame::Error));
                self.frames.push_back(SseFrame::Event {
                    name: "resync".to_owned(),
                    data: r#"{"reason":"client_overflow"}"#.to_owned(),
                });
                self.has_overflow_resync = true;
            }
        } else {
            self.frames.push_back(SseFrame::Event { name, data });
        }
        if let Some(waker) = self.waker.take() {
            waker.wake();
        }
    }

    fn push_open(&mut self) {
        if self.is_closed {
            return;
        }
        if self.frames.len() < MAX_QUEUE_FRAMES {
            self.frames.push_back(SseFrame::Open);
        }
        if let Some(waker) = self.waker.take() {
            waker.wake();
        }
    }

    fn push_error_and_close(&mut self) {
        if self.is_closed {
            return;
        }
        self.is_closed = true;
        self.frames.push_back(SseFrame::Error);
        if let Some(waker) = self.waker.take() {
            waker.wake();
        }
    }
}

struct NamedListener {
    name: &'static str,
    callback: Closure<dyn FnMut(web_sys::MessageEvent)>,
}

/// Leak-free browser `EventSource` stream that detaches listeners and closes on drop or error.
pub struct EventSourceStream {
    source: web_sys::EventSource,
    state: Rc<RefCell<QueueState>>,
    listeners: Vec<NamedListener>,
    _onopen: Closure<dyn FnMut(web_sys::Event)>,
    _onerror: Closure<dyn FnMut(web_sys::Event)>,
}

impl EventSourceStream {
    /// Opens a credentialed same-origin `EventSource` subscribed to `event_names`.
    pub fn open(url: &str, event_names: &[&'static str]) -> Result<Self, ApiError> {
        let init = web_sys::EventSourceInit::new();
        init.set_with_credentials(true);
        let source = web_sys::EventSource::new_with_event_source_init_dict(url, &init)
            .map_err(|_| ApiError::Unavailable)?;

        let state = Rc::new(RefCell::new(QueueState {
            frames: VecDeque::new(),
            is_closed: false,
            has_overflow_resync: false,
            waker: None,
        }));

        let open_state = state.clone();
        let onopen = Closure::<dyn FnMut(web_sys::Event)>::new(move |_event: web_sys::Event| {
            open_state.borrow_mut().push_open();
        });
        source.set_onopen(Some(onopen.as_ref().unchecked_ref()));

        // Close immediately on transport error so the browser never retries with stale query cursors.
        let err_source = source.clone();
        let err_state = state.clone();
        let onerror = Closure::<dyn FnMut(web_sys::Event)>::new(move |_event: web_sys::Event| {
            err_source.close();
            err_state.borrow_mut().push_error_and_close();
        });
        source.set_onerror(Some(onerror.as_ref().unchecked_ref()));

        let mut listeners = Vec::with_capacity(event_names.len());
        for &name in event_names {
            let ev_state = state.clone();
            let callback = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(
                move |ev: web_sys::MessageEvent| {
                    let data = ev.data().as_string().unwrap_or_default();
                    ev_state.borrow_mut().push_event(name.to_owned(), data);
                },
            );
            if source
                .add_event_listener_with_callback(name, callback.as_ref().unchecked_ref())
                .is_err()
            {
                detach_all(&source, &listeners);
                source.set_onopen(None);
                source.set_onerror(None);
                source.close();
                return Err(ApiError::Unavailable);
            }
            listeners.push(NamedListener { name, callback });
        }

        Ok(Self {
            source,
            state,
            listeners,
            _onopen: onopen,
            _onerror: onerror,
        })
    }

    /// Explicitly closes the underlying `EventSource`.
    pub fn close(&self) {
        self.source.close();
        let mut inner = self.state.borrow_mut();
        inner.is_closed = true;
        if let Some(waker) = inner.waker.take() {
            waker.wake();
        }
    }

    /// Awaits the next [`SseFrame`] without requiring callers to import `StreamExt`.
    pub async fn next_frame(&mut self) -> Option<SseFrame> {
        futures_util::StreamExt::next(self).await
    }
}

impl Stream for EventSourceStream {
    type Item = SseFrame;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let mut inner = self.state.borrow_mut();
        if let Some(frame) = inner.frames.pop_front() {
            if inner.frames.is_empty() {
                inner.has_overflow_resync = false;
            }
            return Poll::Ready(Some(frame));
        }
        if inner.is_closed {
            return Poll::Ready(None);
        }
        inner.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl Drop for EventSourceStream {
    fn drop(&mut self) {
        detach_all(&self.source, &self.listeners);
        self.source.set_onopen(None);
        self.source.set_onerror(None);
        self.source.close();
    }
}

fn detach_all(source: &web_sys::EventSource, listeners: &[NamedListener]) {
    for listener in listeners {
        let _ = source.remove_event_listener_with_callback(
            listener.name,
            listener.callback.as_ref().unchecked_ref(),
        );
    }
}
