//! Session attachment service trait, `Gatehouse` implementation, and preview loader.

mod gatehouse;
mod preview;
mod spec;

pub(crate) use spec::{AttachmentQuota, KIND_ATTACHMENTS, KIND_COUNTS, StoredAttachment};
pub use spec::{MAX_SESSION_ATTACHMENT_BYTES, MAX_SESSION_ATTACHMENTS, SessionAttachments};
