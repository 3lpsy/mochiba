//! Stash store re-export and pure-Rust attachment/text merge helpers.

use std::collections::BTreeSet;

use gatehouse_webui_model::{AttachmentUploadState, DraftAttachment};
use gatehouse_wire::{MAX_MESSAGE_ATTACHMENTS, RequestId, SessionAttachment, SessionId};
use mochiba_webui_component_attachments::draft_attachment_from_persisted;

pub use mochiba_webui_provider_workbench::persistence::{
    ComposerStashStore as Stash, MAX_STASH_ENTRIES, StashEntry,
};

/// Extracts uploaded (`Ready`) attachment metadata from composer drafts for stashing.
pub fn ready_attachments_for_stash(items: &[DraftAttachment]) -> Vec<SessionAttachment> {
    let mut seen = BTreeSet::new();
    items
        .iter()
        .filter_map(|item| match &item.state {
            AttachmentUploadState::Ready { meta } if seen.insert(meta.attachment_id) => {
                Some(meta.clone())
            }
            _ => None,
        })
        .collect()
}

/// Merges recalled stash text onto any remaining draft text.
pub fn merge_recalled_text(remaining: &str, saved: &str) -> String {
    if remaining.is_empty() {
        saved.to_owned()
    } else if saved.is_empty() {
        remaining.to_owned()
    } else {
        format!("{remaining}\n{saved}")
    }
}

/// Restores session-matching attachments into `current`, returning `(restored, skipped_cross_session)`.
pub fn merge_recalled_attachments(
    current: &mut Vec<DraftAttachment>,
    recalled: &[SessionAttachment],
    target_session: Option<SessionId>,
) -> (usize, usize) {
    let mut existing_ids: BTreeSet<RequestId> = current
        .iter()
        .flat_map(|item| match &item.state {
            AttachmentUploadState::Ready { meta } => [item.id, meta.attachment_id],
            _ => [item.id, item.id],
        })
        .collect();
    let mut restored = 0;
    let mut skipped_cross_session = 0;
    for meta in recalled {
        if target_session != Some(meta.session_id) {
            skipped_cross_session += 1;
            continue;
        }
        if current.len() >= MAX_MESSAGE_ATTACHMENTS {
            break;
        }
        if existing_ids.insert(meta.attachment_id) {
            current.push(draft_attachment_from_persisted(meta.clone()));
            restored += 1;
        }
    }
    (restored, skipped_cross_session)
}

/// Builds a concise user notice after recalling a stash entry.
pub fn recall_notice(restored_attachments: usize, skipped_cross_session: usize) -> String {
    if skipped_cross_session > 0 {
        let noun = if skipped_cross_session == 1 {
            "attachment"
        } else {
            "attachments"
        };
        if restored_attachments > 0 {
            format!(
                "Restored stash ({restored_attachments} attached; {skipped_cross_session} {noun} from another session skipped)."
            )
        } else {
            format!(
                "Restored stash text ({skipped_cross_session} {noun} from another session cannot attach here)."
            )
        }
    } else {
        String::new()
    }
}

/// Formats a compact relative age label for a stash entry timestamp.
pub fn format_stash_age(created_at_ms: u64, now_ms: u64) -> String {
    let diff_secs = now_ms.saturating_sub(created_at_ms) / 1000;
    if diff_secs < 60 {
        "Just now".to_owned()
    } else if diff_secs < 3600 {
        format!("{}m ago", diff_secs / 60)
    } else if diff_secs < 86_400 {
        format!("{}h ago", diff_secs / 3600)
    } else {
        format!("{}d ago", diff_secs / 86_400)
    }
}
