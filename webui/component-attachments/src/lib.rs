#![allow(non_snake_case)]

mod handles;
mod preview;
mod selection;
mod upload;

pub use handles::AttachmentHandles;
pub use preview::Previews;
pub use selection::{
    add_browser_files, add_browser_selection, add_input_files, add_large_paste, clipboard_files,
};
pub use upload::{
    EXPIRED_ATTACHMENT_MESSAGE, apply_server_attachment_reconciliation, clear_all_attachments,
    draft_attachment_from_persisted, pump_uploads, reconcile_session_attachments,
    remove_attachment, retry_attachment, upload_all_for_session, upload_snapshot_for_session,
};
