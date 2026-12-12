use gatehouse_webui_model::{AttachmentUploadState, DraftAttachment, Mention};
use gatehouse_wire::{AttachmentKind, RequestId, SessionAttachment, SessionId};

use super::store::{
    MAX_STASH_ENTRIES, Stash, merge_recalled_attachments, merge_recalled_text,
    ready_attachments_for_stash, recall_notice,
};
use crate::mentions::choices::{Commands, choices};

fn sample_attachment(session_id: SessionId, filename: &str) -> SessionAttachment {
    SessionAttachment {
        attachment_id: RequestId::new(),
        session_id,
        filename: filename.to_owned(),
        media_type: "text/plain".to_owned(),
        kind: AttachmentKind::Text,
        byte_size: 128,
        sha256: "b".repeat(64),
        width: None,
        height: None,
        has_preview: false,
        created_at_unix_seconds: 1_760_000_000,
    }
}

#[test]
fn slash_sta_orders_stash_before_stashes() {
    let mention = Mention::at("Review the branch /sta", "Review the branch /sta".len())
        .expect("slash mention");
    let rows = choices(
        &mention,
        &[],
        &[],
        &[],
        &[],
        Commands {
            has_stash: false,
            has_session: true,
        },
        &[],
    );
    assert!(rows.len() >= 2);
    assert_eq!(rows[0].label, "/stash");
    assert_eq!(rows[0].insert, "stash");
    assert_eq!(rows[1].label, "/stashes");
    assert_eq!(rows[1].insert, "stashes");
}

#[test]
fn stash_100_slots_and_cross_session_attachment_recall() {
    let s1 = SessionId::new();
    let s2 = SessionId::new();
    let att_s1 = sample_attachment(s1, "patch.diff");
    let att_s2 = sample_attachment(s2, "other.png");
    let mut stash = Stash::default();

    let draft_items = vec![
        DraftAttachment {
            id: att_s1.attachment_id,
            name: att_s1.filename.clone(),
            mime: att_s1.media_type.clone(),
            kind: att_s1.kind,
            byte_size: att_s1.byte_size,
            state: AttachmentUploadState::Ready {
                meta: att_s1.clone(),
            },
        },
        DraftAttachment::queued(
            RequestId::new(),
            "not-uploaded.txt".into(),
            "text/plain".into(),
            AttachmentKind::Text,
            10,
        )
        .unwrap(),
    ];
    let ready = ready_attachments_for_stash(&draft_items);
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0].attachment_id, att_s1.attachment_id);

    stash
        .save_entry(Some(s1), "apply patch".into(), ready, 100)
        .expect("stash first");
    assert!(stash.is_attachment_referenced(att_s1.attachment_id));

    for i in 1..MAX_STASH_ENTRIES {
        stash
            .save_entry(Some(s1), format!("slot {i}"), vec![], 100 + i as u64)
            .expect("within 100 slots");
    }
    assert!(
        stash
            .save_entry(Some(s1), "overflow".into(), vec![], 999)
            .is_err()
    );

    // Search by attachment filename finds the first entry.
    let found = stash.search("patch.diff");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].text, "apply patch");

    // Cross-session recall skips attachments belonging to another session.
    let mut composer_items = Vec::new();
    let (restored, skipped) =
        merge_recalled_attachments(&mut composer_items, &[att_s1.clone(), att_s2], Some(s1));
    assert_eq!(restored, 1);
    assert_eq!(skipped, 1);
    assert_eq!(composer_items.len(), 1);
    assert!(recall_notice(restored, skipped).contains("from another session skipped"));

    // Deduplicating an already-present attachment does not duplicate it.
    let (restored_again, skipped_again) =
        merge_recalled_attachments(&mut composer_items, &[att_s1], Some(s1));
    assert_eq!(restored_again, 0);
    assert_eq!(skipped_again, 0);
    assert_eq!(composer_items.len(), 1);

    assert_eq!(merge_recalled_text("prefix", "saved"), "prefix\nsaved");
    assert_eq!(merge_recalled_text("", "saved"), "saved");
}
