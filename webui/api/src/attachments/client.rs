//! Session attachment endpoints, URL builders, and `Client` upload entrypoints.

use std::pin::Pin;
use std::rc::Rc;

use gatehouse_wire::{RequestId, SessionAttachment, SessionId};
use serde::Deserialize;

use crate::{ApiError, Client};

#[derive(Debug, Clone, Deserialize)]
pub struct AttachmentList {
    pub items: Vec<SessionAttachment>,
}

pub type UploadFuture = Pin<Box<dyn Future<Output = Result<SessionAttachment, ApiError>>>>;

/// Handle returned alongside an attachment upload to abort an in-flight XHR cleanly.
#[derive(Clone)]
pub struct UploadHandle {
    pub(super) abort: Rc<dyn Fn()>,
}

impl UploadHandle {
    pub fn abort(&self) {
        (self.abort)();
    }
}

/// Builds a same-origin upload URL with percent-encoded UTF-8 filename and optional metadata.
pub fn attachment_upload_url(
    session: SessionId,
    filename: &str,
    attachment_id: Option<RequestId>,
    expected_sha256: Option<&str>,
) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    serializer.append_pair("filename", filename);
    if let Some(id) = attachment_id {
        serializer.append_pair("attachment_id", &id.to_string());
    }
    if let Some(sha) = expected_sha256 {
        serializer.append_pair("expected_sha256", sha);
    }
    format!(
        "/api/v1/sessions/{session}/attachments?{}",
        serializer.finish()
    )
}

/// Builds the same-origin download/preview URL for a session attachment.
pub fn attachment_download_url(
    session: SessionId,
    attachment_id: RequestId,
    force_download: bool,
) -> String {
    if force_download {
        format!("/api/v1/sessions/{session}/attachments/{attachment_id}?download=1")
    } else {
        format!("/api/v1/sessions/{session}/attachments/{attachment_id}")
    }
}

/// Builds the same-origin streaming content URL for a workspace file path.
pub fn workspace_content_url(session: SessionId, path: &str, force_download: bool) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    serializer.append_pair("path", path);
    if force_download {
        serializer.append_pair("download", "1");
    }
    format!(
        "/api/v1/sessions/{session}/filesystem/content?{}",
        serializer.finish()
    )
}

impl Client {
    pub async fn list_attachments(
        &self,
        session: SessionId,
    ) -> Result<Vec<SessionAttachment>, ApiError> {
        let page: AttachmentList = self
            .get(&format!("/api/v1/sessions/{session}/attachments"))
            .await?;
        Ok(page.items)
    }

    pub async fn delete_attachment(
        &self,
        session: SessionId,
        attachment_id: RequestId,
    ) -> Result<(), ApiError> {
        let _: serde_json::Value = self
            .delete(&format!(
                "/api/v1/sessions/{session}/attachments/{attachment_id}"
            ))
            .await?;
        Ok(())
    }

    /// Streams a browser `Blob`/`File` natively via XHR without copying bytes into WASM memory.
    #[cfg(target_arch = "wasm32")]
    pub fn upload_attachment_file(
        &self,
        session: SessionId,
        filename: String,
        attachment_id: Option<RequestId>,
        expected_sha256: Option<String>,
        blob: web_sys::Blob,
        on_progress: impl Fn(u64, u64) + 'static,
    ) -> (UploadHandle, UploadFuture) {
        super::xhr::start_upload(
            self.clone(),
            session,
            filename,
            attachment_id,
            expected_sha256,
            blob,
            Box::new(on_progress),
        )
    }

    /// Non-browser stub returning `ApiError::BrowserRequired` while keeping native builds clean.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn upload_attachment_file(
        &self,
        _session: SessionId,
        _filename: String,
        _attachment_id: Option<RequestId>,
        _expected_sha256: Option<String>,
        _on_progress: impl Fn(u64, u64) + 'static,
    ) -> (UploadHandle, UploadFuture) {
        let client = self.clone();
        let handle = UploadHandle {
            abort: Rc::new(|| {}),
        };
        let fut = Box::pin(async move {
            client.await_hold().await;
            Err(ApiError::BrowserRequired)
        });
        (handle, fut)
    }
}
