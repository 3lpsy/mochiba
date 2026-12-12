//! Zero-copy WASM XHR streaming upload with RAII handler detachment and abort on drop.

use std::cell::{Cell, RefCell};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use gatehouse_wire::{RequestId, SessionAttachment, SessionId};
use wasm_bindgen::{JsCast as _, closure::Closure};

use super::{UploadFuture, UploadHandle, attachment_upload_url};
use crate::{ApiError, Client};

struct SignalState {
    result: Option<Result<SessionAttachment, ApiError>>,
    is_done: bool,
    waker: Option<Waker>,
}

struct OneshotFuture(Rc<RefCell<SignalState>>);

impl Future for OneshotFuture {
    type Output = Result<SessionAttachment, ApiError>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut state = self.0.borrow_mut();
        if let Some(res) = state.result.take() {
            return Poll::Ready(res);
        }
        state.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

/// Detaches all JS event closures and aborts an incomplete XHR if the upload future drops early.
struct XhrGuard {
    xhr: web_sys::XmlHttpRequest,
    xhr_slot: Rc<RefCell<Option<web_sys::XmlHttpRequest>>>,
    state: Rc<RefCell<SignalState>>,
    _progress_cb: Closure<dyn FnMut(web_sys::ProgressEvent)>,
    _onload: Closure<dyn FnMut()>,
    _onerror: Closure<dyn FnMut()>,
    _onabort: Closure<dyn FnMut()>,
}

impl Drop for XhrGuard {
    fn drop(&mut self) {
        if let Ok(upload) = self.xhr.upload() {
            upload.set_onprogress(None);
        }
        self.xhr.set_onload(None);
        self.xhr.set_onerror(None);
        self.xhr.set_onabort(None);
        *self.xhr_slot.borrow_mut() = None;
        let is_done = self.state.borrow().is_done;
        if !is_done {
            let _ = self.xhr.abort();
        }
    }
}

fn resolve(state: &Rc<RefCell<SignalState>>, value: Result<SessionAttachment, ApiError>) {
    let mut inner = state.borrow_mut();
    if !inner.is_done {
        inner.is_done = true;
        inner.result = Some(value);
        if let Some(waker) = inner.waker.take() {
            waker.wake();
        }
    }
}

fn map_status(status: u16, body: &str) -> Result<SessionAttachment, ApiError> {
    match status {
        200 | 201 => serde_json::from_str(body).map_err(|_| ApiError::InvalidResponse),
        401 => Err(ApiError::Unauthenticated),
        403 => Err(ApiError::Forbidden),
        404 => Err(ApiError::NotFound),
        409 => Err(ApiError::Conflict),
        410 => Err(ApiError::RuntimeUnavailable),
        501 => Err(ApiError::Unsupported),
        400 | 413 | 415 | 422 => Err(ApiError::Invalid),
        _ => Err(ApiError::Unavailable),
    }
}

fn attach_handlers(
    xhr: web_sys::XmlHttpRequest,
    xhr_slot: Rc<RefCell<Option<web_sys::XmlHttpRequest>>>,
    state: Rc<RefCell<SignalState>>,
    client: Client,
    on_progress: Box<dyn Fn(u64, u64)>,
) -> XhrGuard {
    let progress_cb =
        Closure::<dyn FnMut(web_sys::ProgressEvent)>::new(move |event: web_sys::ProgressEvent| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let loaded = event.loaded().max(0.0) as u64;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let total = event.total().max(0.0) as u64;
            on_progress(loaded, total);
        });
    if let Ok(upload) = xhr.upload() {
        upload.set_onprogress(Some(progress_cb.as_ref().unchecked_ref()));
    }

    let load_xhr = xhr.clone();
    let load_state = state.clone();
    let onload = Closure::<dyn FnMut()>::new(move || {
        let status = load_xhr.status().unwrap_or(0);
        let body = load_xhr.response_text().ok().flatten().unwrap_or_default();
        let mapped = map_status(status, &body);
        if mapped == Err(ApiError::Unauthenticated) {
            client.notify_unauthenticated();
        }
        resolve(&load_state, mapped);
    });
    xhr.set_onload(Some(onload.as_ref().unchecked_ref()));

    let err_state = state.clone();
    let onerror = Closure::<dyn FnMut()>::new(move || {
        resolve(&err_state, Err(ApiError::Unavailable));
    });
    xhr.set_onerror(Some(onerror.as_ref().unchecked_ref()));

    let abort_state = state.clone();
    let onabort = Closure::<dyn FnMut()>::new(move || {
        resolve(&abort_state, Err(ApiError::Unavailable));
    });
    xhr.set_onabort(Some(onabort.as_ref().unchecked_ref()));

    XhrGuard {
        xhr,
        xhr_slot,
        state,
        _progress_cb: progress_cb,
        _onload: onload,
        _onerror: onerror,
        _onabort: onabort,
    }
}

pub(super) fn start_upload(
    client: Client,
    session: SessionId,
    filename: String,
    attachment_id: Option<RequestId>,
    expected_sha256: Option<String>,
    blob: web_sys::Blob,
    on_progress: Box<dyn Fn(u64, u64)>,
) -> (UploadHandle, UploadFuture) {
    let aborted = Rc::new(Cell::new(false));
    let xhr_slot: Rc<RefCell<Option<web_sys::XmlHttpRequest>>> = Rc::default();

    let abort_flag = aborted.clone();
    let abort_slot = xhr_slot.clone();
    let handle = UploadHandle {
        abort: Rc::new(move || {
            abort_flag.set(true);
            if let Some(xhr) = abort_slot.borrow().as_ref() {
                let _ = xhr.abort();
            }
        }),
    };

    let fut = Box::pin(async move {
        // Honor auth hold before reading the fresh CSRF token.
        client.await_hold().await;
        if aborted.get() {
            return Err(ApiError::Unavailable);
        }
        let Some(csrf) = client.csrf_token_snapshot() else {
            return Err(ApiError::Unauthenticated);
        };
        let url = attachment_upload_url(
            session,
            &filename,
            attachment_id,
            expected_sha256.as_deref(),
        );
        let xhr = web_sys::XmlHttpRequest::new().map_err(|_| ApiError::Unavailable)?;
        xhr.open("POST", &url).map_err(|_| ApiError::Invalid)?;
        xhr.set_with_credentials(true);
        xhr.set_request_header("X-CSRF-Token", &csrf)
            .map_err(|_| ApiError::Invalid)?;
        *xhr_slot.borrow_mut() = Some(xhr.clone());

        let state = Rc::new(RefCell::new(SignalState {
            result: None,
            is_done: false,
            waker: None,
        }));
        let guard = attach_handlers(
            xhr.clone(),
            xhr_slot.clone(),
            state.clone(),
            client,
            on_progress,
        );

        if xhr.send_with_opt_blob(Some(&blob)).is_err() {
            drop(guard);
            return Err(ApiError::Unavailable);
        }

        let output = OneshotFuture(state).await;
        drop(guard);
        output
    });

    (handle, fut)
}
