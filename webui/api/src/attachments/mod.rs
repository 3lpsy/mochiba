//! Session attachment API methods, safe URL builders, and zero-copy WASM XHR streaming upload.

mod client;
#[cfg(target_arch = "wasm32")]
mod xhr;

pub use client::{
    AttachmentList, UploadFuture, UploadHandle, attachment_download_url, attachment_upload_url,
    workspace_content_url,
};
