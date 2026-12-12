use crate::{SessionAttachments as _, classify, content_headers};
use bytes::Bytes;
use futures_util::stream;
use gatehouse_wire::{
    ApprovalPolicy, AttachmentKind, ExecutionTarget, HarnessKind, MAX_ATTACHMENT_PREVIEW_BYTES,
    MAX_RICH_MESSAGE_BYTES, RequestId, SessionAction, SessionId, SessionIdentity,
    StartSessionEnvelope, StartSessionRequest, TurnId,
};
use image::{ImageBuffer, ImageFormat, Rgb};
use mochiba_state::{Gatehouse, SessionRecord, service::change};
use std::io::Cursor;
use std::time::Duration;

fn png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut img = ImageBuffer::<Rgb<u8>, Vec<u8>>::new(width, height);
    for (col, row, pixel) in img.enumerate_pixels_mut() {
        let red = u8::try_from(((col * 37 + row * 17) ^ (col >> 2)) & 0xff).unwrap();
        let green = u8::try_from(((row * 53 + col * 11) ^ (row >> 1)) & 0xff).unwrap();
        let blue = u8::try_from((col.wrapping_mul(row) + 19) & 0xff).unwrap();
        *pixel = Rgb([red, green, blue]);
    }
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

async fn seed_session(
    server: &Gatehouse,
    actor: &mochiba_state::Principal,
    status: &str,
    actions: &[SessionAction],
) -> SessionId {
    let mut profile = mochiba_testkit::profile();
    profile.allowed_actions = actions.iter().copied().collect();
    server
        .save("profiles", &profile.id.to_string(), None, &profile)
        .await
        .unwrap();
    let session_id = SessionId::new();
    let record = SessionRecord {
        id: session_id,
        owner_id: actor.actor_id,
        machine_id: "machine-1".into(),
        status: status.into(),
        last_worker_sequence: None,
        started_runtime_epoch: None,
        start: StartSessionEnvelope {
            idempotency_key: gatehouse_wire::CommandId::new(),
            actor_id: actor.actor_id,
            request: StartSessionRequest {
                session_id,
                profile_id: profile.id,
                owner_id: actor.actor_id,
                harness: HarnessKind::Claude,
                workspace: "/workspace".into(),
                execution: ExecutionTarget::Local {
                    identity: SessionIdentity::Daemon,
                },
                allowed_actions: actions.iter().copied().collect(),
                options: gatehouse_wire::HarnessOptions {
                    approval_policy: ApprovalPolicy::Untrusted,
                    ..Default::default()
                },
                assets: Vec::new(),
            },
        },
        failure_reason: None,
        last_sequence: 0,
        credential_requests: Vec::new(),
        profile_credential_requests: Vec::new(),
        remote_assets: Vec::new(),
        remote_asset_credential_requests: Vec::new(),
        external_mcp_servers: Vec::new(),
        external_mcp_credential_requests: Vec::new(),
        inline_catalog_asset_count: 0,
        revocation_pending: false,
        revocation_reason: None,
        pending_network_prompts: std::collections::BTreeSet::new(),
        has_pending_tool_approval: false,
        pre_approval_status: None,
        parent_session_id: None,
        spawn_depth: 0,
        spawned_by_agent: false,
        owner_auth_epoch: None,
        egress_placement: gatehouse_wire::EgressPlacement::default(),
        egress_credential_ids: Vec::new(),
    };
    server
        .save("sessions", &session_id.to_string(), None, &record)
        .await
        .unwrap();
    session_id
}

#[test]
fn magic_byte_classification_and_gif_bounds_work() {
    let png = png_bytes(8, 8);
    let d = classify("photo.png", &png).unwrap();
    assert_eq!(d.media_type, "image/png");
    assert_eq!(d.kind, AttachmentKind::Image);
    assert!(d.is_raster_previewable);

    let gif = [b'G', b'I', b'F', b'8', b'9', b'a', 10, 0, 20, 0];
    let d = classify("anim.gif", &gif).unwrap();
    assert_eq!(d.media_type, "image/gif");
    assert_eq!((d.width, d.height), (Some(10), Some(20)));
    assert!(!d.is_raster_previewable);

    // Oversized GIF dimension (> 8192) rejected.
    let bad_gif = [b'G', b'I', b'F', b'8', b'9', b'a', 0x01, 0x20, 10, 0];
    assert!(classify("huge.gif", &bad_gif).is_err());

    let pdf = classify("doc.pdf", b"%PDF-1.7\n...").unwrap();
    assert_eq!(pdf.media_type, "application/pdf");
    assert_eq!(pdf.kind, AttachmentKind::Pdf);

    // Spoofed PDF extension containing HTML rejected.
    assert!(classify("fake.pdf", b"<html><script>alert(1)</script></html>").is_err());

    let svg = classify(
        "logo.svg",
        b"<svg xmlns='http://www.w3.org/2000/svg'></svg>",
    )
    .unwrap();
    assert_eq!(svg.media_type, "image/svg+xml");
    assert_eq!(svg.kind, AttachmentKind::Svg);

    let wav = classify("clip.wav", b"RIFF\x24\x00\x00\x00WAVEfmt ").unwrap();
    assert_eq!(wav.kind, AttachmentKind::Audio);
    assert_eq!(wav.media_type, "audio/wav");

    let zip = classify("bundle.zip", b"PK\x03\x04rest").unwrap();
    assert_eq!(zip.kind, AttachmentKind::Archive);

    let json = classify("data.json", b"{\"ok\":true}").unwrap();
    assert_eq!(json.kind, AttachmentKind::Json);

    let csv = classify("rows.csv", b"a,b\n1,2\n").unwrap();
    assert_eq!(csv.kind, AttachmentKind::Csv);

    let md = classify("notes.md", b"# Title\n").unwrap();
    assert_eq!(md.kind, AttachmentKind::Markdown);

    let html = classify("page.html", b"<!doctype html><html></html>").unwrap();
    assert_eq!(html.kind, AttachmentKind::Html);
}

#[test]
fn content_headers_enforce_inline_pdf_and_sandboxed_untrusted_types() {
    let pdf = content_headers("application/pdf", "日本語-report.pdf", false);
    assert!(pdf.content_disposition.starts_with("inline;"));
    assert!(pdf.content_disposition.contains("filename*=UTF-8''"));
    assert!(!pdf.content_security_policy.contains("sandbox"));
    assert!(pdf.content_security_policy.contains("object-src 'self'"));

    let pdf_dl = content_headers("application/pdf", "report.pdf", true);
    assert!(pdf_dl.content_disposition.starts_with("attachment;"));
    assert!(pdf_dl.content_security_policy.contains("sandbox"));

    let svg = content_headers("image/svg+xml", "icon.svg", false);
    assert!(svg.content_disposition.starts_with("attachment;"));
    assert!(svg.content_security_policy.contains("sandbox"));

    let html = content_headers("text/html", "index.html", false);
    assert!(html.content_disposition.starts_with("attachment;"));
    assert!(html.content_security_policy.contains("sandbox"));

    let png = content_headers("image/png", "shot.png", false);
    assert!(png.content_disposition.starts_with("inline;"));
    assert!(png.content_security_policy.contains("sandbox"));
}

#[tokio::test]
async fn large_raster_generates_bounded_preview_fitting_four_images_in_rich_message() {
    let (_dir, server, actor, _) = mochiba_testkit::fixture().await;
    let session = seed_session(
        &server,
        &actor,
        "running",
        &[SessionAction::SendInput, SessionAction::BrowseFiles],
    )
    .await;

    // Generate a high-entropy PNG exceeding 160 KiB so preview downscaling triggers.
    let big_png = png_bytes(700, 700);
    assert!(big_png.len() > MAX_ATTACHMENT_PREVIEW_BYTES);

    let mut images = Vec::new();
    for idx in 0..4 {
        let meta = server
            .upload_attachment_stream(
                &actor,
                session,
                format!("big-{idx}.png"),
                None,
                None,
                stream::iter([Ok::<Bytes, ()>(Bytes::from(big_png.clone()))]),
            )
            .await
            .unwrap();
        assert!(meta.has_preview);
        assert_eq!(meta.byte_size, big_png.len() as u64);
        assert_eq!((meta.width, meta.height), (Some(700), Some(700)));
        let preview = server
            .load_preview_image(&actor, session, meta.attachment_id)
            .await
            .unwrap()
            .unwrap();
        server
            .ensure_preview_image(&actor, session, &preview)
            .await
            .unwrap();
        images.push(preview);
    }
    let command = gatehouse_wire::HarnessCommand::SendRichMessage {
        turn_id: TurnId::new(),
        text: "compare all four".into(),
        images,
    };
    let encoded = serde_json::to_vec(&command).unwrap();
    assert!(encoded.len() <= MAX_RICH_MESSAGE_BYTES);
    gatehouse_wire::EnsureValid::ensure_valid(&command).unwrap();
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn idempotent_upload_conflict_delete_and_batched_purge_work() {
    let (_dir, server, actor, _) = mochiba_testkit::fixture().await;
    let session = seed_session(&server, &actor, "running", &[SessionAction::SendInput]).await;

    let id = RequestId::new();
    let first = server
        .upload_attachment_stream(
            &actor,
            session,
            "notes.txt".into(),
            Some(id),
            None,
            stream::iter([Ok::<Bytes, ()>(Bytes::from_static(b"hello world"))]),
        )
        .await
        .unwrap();
    // Same id + same sha256 is idempotent.
    let replay = server
        .upload_attachment_stream(
            &actor,
            session,
            "notes.txt".into(),
            Some(id),
            Some(first.sha256.clone()),
            stream::iter([Ok::<Bytes, ()>(Bytes::from_static(b"hello world"))]),
        )
        .await
        .unwrap();
    assert_eq!(first, replay);

    // Same id + different payload returns 409 Conflict.
    let conflict = server
        .upload_attachment_stream(
            &actor,
            session,
            "notes.txt".into(),
            Some(id),
            None,
            stream::iter([Ok::<Bytes, ()>(Bytes::from_static(b"mutated"))]),
        )
        .await;
    assert!(matches!(
        conflict,
        Err(mochiba_state::ServerError::Conflict)
    ));

    // Referenced attachment cannot be deleted.
    let changes = server
        .mark_attachments_referenced_changes(&actor, session, &[id])
        .await
        .unwrap();
    server.store.apply(changes).await.unwrap();
    assert!(matches!(
        server
            .delete_unreferenced_attachment(&actor, session, id)
            .await,
        Err(mochiba_state::ServerError::Conflict)
    ));

    // Seed > 100 attachments and verify batched purge cleans all of them.
    for i in 0..105 {
        let _ = server
            .upload_attachment_stream(
                &actor,
                session,
                format!("f-{i}.txt"),
                None,
                None,
                stream::iter([Ok::<Bytes, ()>(Bytes::from_static(b"x"))]),
            )
            .await
            .unwrap();
    }
    let purged = server.purge_session_attachments(session).await.unwrap();
    assert_eq!(purged, 106);
    assert_eq!(
        server
            .list_session_attachments(&actor, session)
            .await
            .unwrap()
            .len(),
        0
    );

    // Sweep reaps unreferenced expired drafts and orphan dirs.
    let draft = server
        .upload_attachment_stream(
            &actor,
            session,
            "draft.txt".into(),
            None,
            None,
            stream::iter([Ok::<Bytes, ()>(Bytes::from_static(b"draft"))]),
        )
        .await
        .unwrap();
    // Backdate created_at so sweep catches it.
    let key = format!("{session}-{}", draft.attachment_id);
    let (doc, mut val): (_, serde_json::Value) =
        server.document("session_attachments", &key).await.unwrap();
    val["attachment"]["created_at_unix_seconds"] = serde_json::json!(1);
    server
        .store
        .apply(vec![
            change("session_attachments", &key, Some(doc.revision), &val).unwrap(),
        ])
        .await
        .unwrap();
    let stats = server
        .sweep_attachments(Duration::from_hours(1), Duration::from_mins(1))
        .await
        .unwrap();
    assert_eq!(stats.expired_drafts, 1);
}
