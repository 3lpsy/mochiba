use super::*;
use gatehouse_wire::*;
fn event(session_id: SessionId, sequence: u64) -> EventEnvelope {
    EventEnvelope {
        session_id,
        sequence,
        emitted_at_unix_ms: 1,
        event: HarnessEvent::Status {
            status: SessionStatus::Ready,
        },
    }
}
#[test]
fn event_pages_deduplicate_and_fail_atomically_on_gaps_or_conflicts() {
    let id = SessionId::new();
    let mut timeline = EventTimeline::new(id);
    timeline.ingest(vec![event(id, 2), event(id, 1)]).unwrap();
    timeline.ingest(vec![event(id, 2)]).unwrap();
    assert_eq!(timeline.events().len(), 2);
    assert_eq!(
        timeline.ingest(vec![event(id, 3), event(id, 5)]),
        Err(TimelineError::Gap)
    );
    assert_eq!(timeline.after(), 2);
    let mut changed = event(id, 2);
    changed.emitted_at_unix_ms = 2;
    assert_eq!(timeline.ingest(vec![changed]), Err(TimelineError::Conflict));
    assert_eq!(
        timeline.ingest(vec![event(SessionId::new(), 3)]),
        Err(TimelineError::Invalid)
    );
}
#[test]
fn image_retry_ignores_stale_upload_and_failed_send_keeps_complete_draft() {
    let mut draft = Draft::default();
    draft.text = "hello".into();
    let id = RequestId::new();
    draft
        .add_image(DraftImage {
            id,
            name: "image.png".into(),
            mime: "image/png".into(),
            byte_length: 12,
            state: UploadState::Selected,
        })
        .unwrap();
    assert_eq!(
        draft.begin_send(RequestId::new(), true),
        Err(DraftError::UploadPending)
    );
    let first = RequestId::new();
    let second = RequestId::new();
    draft.begin_upload(id, first).unwrap();
    draft.begin_upload(id, second).unwrap();
    assert_eq!(
        draft.finish_upload(id, first, Ok("stale".into())),
        Err(DraftError::Stale)
    );
    draft
        .finish_upload(id, second, Ok("image-id".into()))
        .unwrap();
    assert_eq!(
        draft.begin_send(RequestId::new(), false),
        Err(DraftError::UnsupportedImages)
    );
    let send = RequestId::new();
    draft.begin_send(send, true).unwrap();
    draft.finish_send(send, false).unwrap();
    assert_eq!(draft.text, "hello");
    assert_eq!(draft.images.len(), 1);
    let send = RequestId::new();
    draft.begin_send(send, true).unwrap();
    draft.text = "next draft".into();
    draft.finish_send(send, true).unwrap();
    assert_eq!(draft.text, "next draft");
    assert!(draft.images.is_empty(), "not empty: {:?}", draft.images);
}
#[test]
fn active_model_changes_only_after_matching_acknowledgement() {
    let mut selection = ModelSelection::default();
    let model = ModelChoice {
        id: "model".into(),
        label: "Model".into(),
        harness: HarnessKind::Claude,
        supports_images: false,
    };
    assert!(
        selection
            .request(RequestId::new(), &model, HarnessKind::Codex, false)
            .is_err()
    );
    assert!(
        selection
            .request(RequestId::new(), &model, HarnessKind::Claude, true)
            .is_err()
    );
    let id = RequestId::new();
    assert!(
        selection
            .request(id, &model, HarnessKind::Claude, false)
            .is_ok()
    );
    assert_eq!(selection.active, None);
    assert!(selection.acknowledge(RequestId::new(), true).is_err());
    assert!(selection.acknowledge(id, false).is_ok());
    assert_eq!(selection.active, None);
    let id = RequestId::new();
    assert!(
        selection
            .request(id, &model, HarnessKind::Claude, false)
            .is_ok()
    );
    assert!(selection.acknowledge(id, true).is_ok());
    assert_eq!(selection.active.as_deref(), Some("model"));
}

#[test]
#[allow(clippy::too_many_lines)]
fn draft_attachments_enforce_100_cap_progress_retry_and_send_gating() {
    let mut draft = Draft::default();
    let session_id = SessionId::new();

    for idx in 0..MAX_MESSAGE_ATTACHMENTS {
        let item = DraftAttachment::queued(
            RequestId::new(),
            format!("file-{idx}.txt"),
            "text/plain".into(),
            AttachmentKind::Text,
            128,
        )
        .expect("valid attachment");
        draft.add_attachment(item).expect("within 100 cap");
    }

    // 101st attachment must be rejected.
    let overflow = DraftAttachment::queued(
        RequestId::new(),
        "overflow.txt".into(),
        "text/plain".into(),
        AttachmentKind::Text,
        128,
    )
    .expect("valid item");
    assert_eq!(draft.add_attachment(overflow), Err(DraftError::Invalid));

    // Size limits: >10 MiB image and >50 MiB file rejected.
    assert_eq!(
        DraftAttachment::queued(
            RequestId::new(),
            "huge.png".into(),
            "image/png".into(),
            AttachmentKind::Image,
            MAX_ATTACHMENT_IMAGE_BYTES + 1,
        ),
        Err(DraftError::Invalid)
    );
    assert_eq!(
        DraftAttachment::queued(
            RequestId::new(),
            "huge.bin".into(),
            "application/octet-stream".into(),
            AttachmentKind::Binary,
            MAX_ATTACHMENT_FILE_BYTES + 1,
        ),
        Err(DraftError::Invalid)
    );

    // Upload lifecycle: Queued -> Uploading -> Failed -> Retry -> Ready -> Send.
    let mut single = Draft::default();
    let id = RequestId::new();
    single
        .add_attachment(
            DraftAttachment::queued(
                id,
                "report.pdf".into(),
                "application/pdf".into(),
                AttachmentKind::Pdf,
                4096,
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(
        single.begin_send(RequestId::new(), false),
        Err(DraftError::UploadPending)
    );

    let first_attempt = RequestId::new();
    single.begin_attachment_upload(id, first_attempt).unwrap();
    single
        .update_attachment_progress(id, first_attempt, 2048, 4096)
        .unwrap();
    assert_eq!(single.attachments[0].progress_percent(), 50);
    assert!(is_attachment_blocking_send(&single.attachments));

    single
        .finish_attachment_upload(id, first_attempt, Err("network timeout".into()))
        .unwrap();
    assert!(single.attachments[0].is_failed());
    assert!(is_attachment_blocking_send(&single.attachments));

    // Retry reuses the same attachment RequestId with a new attempt ID.
    let retry_attempt = RequestId::new();
    single.begin_attachment_upload(id, retry_attempt).unwrap();
    let meta = SessionAttachment {
        attachment_id: id,
        session_id,
        filename: "report.pdf".into(),
        media_type: "application/pdf".into(),
        kind: AttachmentKind::Pdf,
        byte_size: 4096,
        sha256: "a".repeat(64),
        width: None,
        height: None,
        has_preview: false,
        created_at_unix_seconds: 1,
    };
    assert_eq!(
        single.finish_attachment_upload(id, first_attempt, Ok(meta.clone())),
        Err(DraftError::Stale)
    );
    single
        .finish_attachment_upload(id, retry_attempt, Ok(meta))
        .unwrap();
    assert!(single.attachments[0].is_ready());
    assert!(!is_attachment_blocking_send(&single.attachments));

    let send_id = RequestId::new();
    let sub = single.begin_send(send_id, false).unwrap();
    assert_eq!(sub.session_attachment_ids, vec![id]);
    single.finish_send(send_id, true).unwrap();
    assert_eq!(single.attachments.len(), 0);
}

#[test]
fn migrate_draft_attachments_resets_foreign_session_ready_items() {
    let old_session = SessionId::new();
    let new_session = SessionId::new();
    let foreign_id = RequestId::new();
    let matching_id = RequestId::new();
    let uploading_id = RequestId::new();

    let mut items = vec![
        DraftAttachment {
            id: foreign_id,
            name: "old.pdf".into(),
            mime: "application/pdf".into(),
            kind: AttachmentKind::Pdf,
            byte_size: 1024,
            state: AttachmentUploadState::Ready {
                meta: SessionAttachment {
                    attachment_id: foreign_id,
                    session_id: old_session,
                    filename: "old.pdf".into(),
                    media_type: "application/pdf".into(),
                    kind: AttachmentKind::Pdf,
                    byte_size: 1024,
                    sha256: "a".repeat(64),
                    width: None,
                    height: None,
                    has_preview: false,
                    created_at_unix_seconds: 1,
                },
            },
        },
        DraftAttachment {
            id: matching_id,
            name: "same.pdf".into(),
            mime: "application/pdf".into(),
            kind: AttachmentKind::Pdf,
            byte_size: 1024,
            state: AttachmentUploadState::Ready {
                meta: SessionAttachment {
                    attachment_id: matching_id,
                    session_id: new_session,
                    filename: "same.pdf".into(),
                    media_type: "application/pdf".into(),
                    kind: AttachmentKind::Pdf,
                    byte_size: 1024,
                    sha256: "b".repeat(64),
                    width: None,
                    height: None,
                    has_preview: false,
                    created_at_unix_seconds: 1,
                },
            },
        },
        DraftAttachment {
            id: uploading_id,
            name: "in-flight.txt".into(),
            mime: "text/plain".into(),
            kind: AttachmentKind::Text,
            byte_size: 64,
            state: AttachmentUploadState::Uploading {
                attempt: RequestId::new(),
                sent: 32,
                total: 64,
            },
        },
    ];

    migrate_draft_attachments_for_session(&mut items, new_session);
    assert!(items[0].is_queued());
    assert!(items[1].is_ready());
    assert!(items[2].is_queued());
}
