//! Bounded-concurrency XHR attachment upload scheduler, retry, and batch upload helpers.

mod batch;
mod pump;
mod reconcile;

pub use batch::{
    clear_all_attachments, remove_attachment, upload_all_for_session, upload_snapshot_for_session,
};
pub use pump::{pump_uploads, retry_attachment};
pub use reconcile::{
    EXPIRED_ATTACHMENT_MESSAGE, apply_server_attachment_reconciliation,
    draft_attachment_from_persisted, reconcile_session_attachments,
};
