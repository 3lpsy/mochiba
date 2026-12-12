//! Browser-only handle side-map isolating `web_sys::Blob`, object URLs, and XHR abort closures.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use gatehouse_webui_api::UploadHandle;
use gatehouse_wire::RequestId;

struct BrowserAttachment {
    blob: web_sys::Blob,
    object_url: Option<String>,
    abort: Option<UploadHandle>,
}

impl Drop for BrowserAttachment {
    fn drop(&mut self) {
        if let Some(abort) = self.abort.take() {
            abort.abort();
        }
        if let Some(url) = self.object_url.take() {
            let _ = web_sys::Url::revoke_object_url(&url);
        }
    }
}

/// Shared handle table keyed by `RequestId`; safely revokes object URLs and aborts XHRs on removal.
#[derive(Clone, Default)]
pub struct AttachmentHandles(Rc<RefCell<BTreeMap<RequestId, BrowserAttachment>>>);

impl PartialEq for AttachmentHandles {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for AttachmentHandles {}

impl AttachmentHandles {
    /// Registers a `Blob`/`File` handle and creates a revocable `blob:` preview URL when requested.
    pub fn insert(&self, id: RequestId, blob: web_sys::Blob, with_preview_url: bool) {
        let object_url = if with_preview_url {
            web_sys::Url::create_object_url_with_blob(&blob).ok()
        } else {
            None
        };
        self.0.borrow_mut().insert(
            id,
            BrowserAttachment {
                blob,
                object_url,
                abort: None,
            },
        );
    }

    pub fn blob(&self, id: RequestId) -> Option<web_sys::Blob> {
        self.0.borrow().get(&id).map(|entry| entry.blob.clone())
    }

    pub fn object_url(&self, id: RequestId) -> Option<String> {
        self.0
            .borrow()
            .get(&id)
            .and_then(|entry| entry.object_url.clone())
    }

    pub fn set_abort(&self, id: RequestId, handle: UploadHandle) {
        if let Some(entry) = self.0.borrow_mut().get_mut(&id) {
            if let Some(previous) = entry.abort.replace(handle) {
                previous.abort();
            }
        } else {
            handle.abort();
        }
    }

    pub fn clear_abort(&self, id: RequestId) {
        if let Some(entry) = self.0.borrow_mut().get_mut(&id) {
            entry.abort = None;
        }
    }

    /// Removes a handle, aborting any active XHR and revoking its preview object URL.
    pub fn remove(&self, id: RequestId) {
        let _ = self.0.borrow_mut().remove(&id);
    }

    pub fn remove_all(&self, ids: &[RequestId]) {
        let mut map = self.0.borrow_mut();
        for id in ids {
            let _ = map.remove(id);
        }
    }
}
