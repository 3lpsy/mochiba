//! Pure-Rust composer attachment metadata and upload state transitions (zero browser deps).

use gatehouse_wire::{
    AttachmentKind, MAX_MESSAGE_ATTACHMENTS, RequestId, SessionAttachment, SessionId,
    is_valid_attachment_filename,
};

use crate::DraftError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachmentUploadState {
    Queued,
    Uploading {
        attempt: RequestId,
        sent: u64,
        total: u64,
    },
    Ready {
        meta: SessionAttachment,
    },
    Failed {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftAttachment {
    pub id: RequestId,
    pub name: String,
    pub mime: String,
    pub kind: AttachmentKind,
    pub byte_size: u64,
    pub state: AttachmentUploadState,
}

impl DraftAttachment {
    /// Creates a new queued attachment after checking filename and size bounds.
    pub fn queued(
        id: RequestId,
        name: String,
        mime: String,
        kind: AttachmentKind,
        byte_size: u64,
    ) -> Result<Self, DraftError> {
        if !is_valid_attachment_filename(&name) || byte_size == 0 || byte_size > kind.max_bytes() {
            return Err(DraftError::Invalid);
        }
        Ok(Self {
            id,
            name,
            mime,
            kind,
            byte_size,
            state: AttachmentUploadState::Queued,
        })
    }

    pub fn is_queued(&self) -> bool {
        matches!(self.state, AttachmentUploadState::Queued)
    }

    pub fn is_uploading(&self) -> bool {
        matches!(self.state, AttachmentUploadState::Uploading { .. })
    }

    pub fn is_ready(&self) -> bool {
        matches!(self.state, AttachmentUploadState::Ready { .. })
    }

    pub fn is_failed(&self) -> bool {
        matches!(self.state, AttachmentUploadState::Failed { .. })
    }

    /// Returns upload progress in `0..=100` for progress bars.
    pub fn progress_percent(&self) -> u8 {
        match self.state {
            AttachmentUploadState::Ready { .. } => 100,
            AttachmentUploadState::Uploading { sent, total, .. } => {
                let denom = total.max(self.byte_size).max(1);
                let pct = sent.saturating_mul(100) / denom;
                u8::try_from(pct.min(100)).unwrap_or(100)
            }
            AttachmentUploadState::Queued | AttachmentUploadState::Failed { .. } => 0,
        }
    }
}

/// Validates and appends a `DraftAttachment` to a list enforcing the 100-item message cap.
pub fn push_draft_attachment(
    list: &mut Vec<DraftAttachment>,
    item: DraftAttachment,
) -> Result<(), DraftError> {
    if list.len() >= MAX_MESSAGE_ATTACHMENTS
        || list.iter().any(|other| other.id == item.id)
        || !is_valid_attachment_filename(&item.name)
        || item.byte_size == 0
        || item.byte_size > item.kind.max_bytes()
    {
        return Err(DraftError::Invalid);
    }
    list.push(item);
    Ok(())
}

/// Transitions an attachment to `Uploading` with a fresh attempt token.
pub fn begin_draft_attachment_upload(
    list: &mut [DraftAttachment],
    id: RequestId,
    attempt: RequestId,
) -> Result<(), DraftError> {
    let item = list
        .iter_mut()
        .find(|entry| entry.id == id)
        .ok_or(DraftError::Stale)?;
    let total = item.byte_size;
    item.state = AttachmentUploadState::Uploading {
        attempt,
        sent: 0,
        total,
    };
    Ok(())
}

/// Updates byte-level progress only when the attempt token still matches the active upload.
pub fn update_draft_attachment_progress(
    list: &mut [DraftAttachment],
    id: RequestId,
    attempt: RequestId,
    sent: u64,
    total: u64,
) -> Result<(), DraftError> {
    let item = list
        .iter_mut()
        .find(|entry| entry.id == id)
        .ok_or(DraftError::Stale)?;
    match item.state {
        AttachmentUploadState::Uploading {
            attempt: current, ..
        } if current == attempt => {
            let effective_total = total.max(item.byte_size);
            item.state = AttachmentUploadState::Uploading {
                attempt,
                sent: sent.min(effective_total),
                total: effective_total,
            };
            Ok(())
        }
        _ => Err(DraftError::Stale),
    }
}

/// Completes or fails an in-flight attachment upload when its attempt token matches.
pub fn finish_draft_attachment_upload(
    list: &mut [DraftAttachment],
    id: RequestId,
    attempt: RequestId,
    result: Result<SessionAttachment, String>,
) -> Result<(), DraftError> {
    let item = list
        .iter_mut()
        .find(|entry| entry.id == id)
        .ok_or(DraftError::Stale)?;
    match item.state {
        AttachmentUploadState::Uploading {
            attempt: current, ..
        } if current == attempt => {}
        _ => return Err(DraftError::Stale),
    }
    item.state = match result {
        Ok(meta) => {
            item.name.clone_from(&meta.filename);
            item.mime.clone_from(&meta.media_type);
            item.kind = meta.kind;
            item.byte_size = meta.byte_size;
            AttachmentUploadState::Ready { meta }
        }
        Err(message) => AttachmentUploadState::Failed {
            message: message.chars().take(256).collect(),
        },
    };
    Ok(())
}

/// True when any attachment is currently uploading or failed and blocks sending.
pub fn is_attachment_blocking_send(list: &[DraftAttachment]) -> bool {
    list.iter()
        .any(|item| item.is_uploading() || item.is_failed())
}

/// Resets drafts uploaded to another session (or still uploading) back to `Queued` for `target`.
pub fn migrate_draft_attachments_for_session(list: &mut [DraftAttachment], target: SessionId) {
    for item in list {
        match &item.state {
            AttachmentUploadState::Ready { meta } if meta.session_id == target => {}
            AttachmentUploadState::Ready { .. } | AttachmentUploadState::Uploading { .. } => {
                item.state = AttachmentUploadState::Queued;
            }
            AttachmentUploadState::Queued | AttachmentUploadState::Failed { .. } => {}
        }
    }
}
