use crate::support::Fixture;
use axum::{
    body::Body,
    http::{HeaderValue, Request, StatusCode, header},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gatehouse_wire::{
    ActorId, CommandId, FilesystemOperation, FilesystemRequest, FilesystemResponse, HarnessKind,
    RequestId, SessionAction, SessionAttachment, SessionId, TurnId,
};
use http_body_util::BodyExt as _;
use image::{ImageBuffer, ImageFormat, Rgb};
use mochiba_accounts::{ApiTokens as _, UserAccounts as _};
use mochiba_filesystem::FilesystemRecord;
use mochiba_sessions::{MessagePage, SessionAdmission as _, SessionPolicy as _};
use orch_control::{ControlLoop, ControlLoopConfig, FilesystemOutcome, GrpcConnector, Heartbeat};
use orch_core::{
    BackendRegistry, CoreError, PolicyBuilder, SessionAttachmentChunk, SessionAttachmentSource,
    SessionManager,
};
use orch_driver::DriverRegistry;
use orch_runtime::BackendKind;
use orch_testkit::{ScriptedBackend, StubDriver};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io::Cursor, sync::Arc, time::Duration};
use tower::ServiceExt as _;

struct GrpcAttachments(GrpcConnector);

#[async_trait::async_trait]
impl SessionAttachmentSource for GrpcAttachments {
    async fn fetch_chunk(
        &self,
        session_id: SessionId,
        attachment_id: RequestId,
        offset: u64,
    ) -> Result<SessionAttachmentChunk, CoreError> {
        self.0
            .fetch_session_attachment_chunk(session_id, attachment_id, offset)
            .await
            .map_err(|_| CoreError::Filesystem(orch_filesystem::FilesystemError::Unavailable))
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn large_png(width: u32, height: u32) -> Vec<u8> {
    let mut img = ImageBuffer::<Rgb<u8>, Vec<u8>>::new(width, height);
    for (col, row, pixel) in img.enumerate_pixels_mut() {
        let red = u8::try_from(((col * 41 + row * 13) ^ (col >> 2)) & 0xff).unwrap();
        let green = u8::try_from(((row * 59 + col * 19) ^ (row >> 1)) & 0xff).unwrap();
        let blue = u8::try_from((col.wrapping_mul(row) + 23) & 0xff).unwrap();
        *pixel = Rgb([red, green, blue]);
    }
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

fn bearer(token: &str) -> HeaderValue {
    HeaderValue::from_str(&format!("Bearer {token}")).unwrap()
}

async fn admin_token(fixture: &Fixture) -> String {
    fixture
        .server
        .issue_token(
            &fixture.admin,
            mochiba_accounts::IssueToken {
                principal: fixture.admin.clone(),
                expires_at: mochiba_state::now() + 3600,
            },
        )
        .await
        .unwrap()
}

async fn upload_attachment(
    app: &axum::Router,
    token: &str,
    session: SessionId,
    encoded_filename: &str,
    bytes: Vec<u8>,
) -> (StatusCode, Vec<u8>) {
    let req = Request::builder()
        .method("POST")
        .uri(format!(
            "/api/v1/sessions/{session}/attachments?filename={encoded_filename}"
        ))
        .header(header::AUTHORIZATION, bearer(token))
        .body(Body::from(bytes))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let body = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, body)
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn attachment_upload_download_range_headers_and_auth_matrix() {
    let fixture = Fixture::new().await;
    let runner = fixture.enroll("att-http").await;
    let _conn = runner.connect(0).await;
    while fixture.machine(&runner.id).await.connection_id.is_none() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let start = fixture.start();
    let session = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();

    let token = admin_token(&fixture).await;
    let app = mochiba_router::router(fixture.server.clone());

    // Stream a > 2 MiB PDF with a percent-encoded UTF-8 filename (proving DefaultBodyLimit bypass).
    let mut big_pdf = b"%PDF-1.7\n".to_vec();
    big_pdf.resize(2 * 1024 * 1024 + 64 * 1024, b'A');
    let encoded_name = "%E6%97%A5%E6%9C%AC%E8%AA%9E-report.pdf";
    let (status, body) =
        upload_attachment(&app, &token, session, encoded_name, big_pdf.clone()).await;
    assert_eq!(status, StatusCode::OK);
    let pdf_meta: SessionAttachment = serde_json::from_slice(&body).unwrap();
    assert_eq!(pdf_meta.filename, "日本語-report.pdf");
    assert_eq!(pdf_meta.media_type, "application/pdf");
    assert_eq!(pdf_meta.byte_size, big_pdf.len() as u64);

    // Inline PDF download has inline disposition and PDF-compatible CSP without sandbox.
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/sessions/{session}/attachments/{}",
                    pdf_meta.attachment_id
                ))
                .header(header::AUTHORIZATION, bearer(&token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
        "nosniff"
    );
    assert_eq!(
        res.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );
    let csp = res
        .headers()
        .get(header::CONTENT_SECURITY_POLICY)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(!csp.contains("sandbox"));
    assert!(csp.contains("object-src 'self'"));
    let disp = res
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(disp.starts_with("inline;"));
    assert!(disp.contains("filename*=UTF-8''"));
    let downloaded = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(downloaded.len(), big_pdf.len());

    // Range request returns 206 Partial Content with exact slice.
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/sessions/{session}/attachments/{}",
                    pdf_meta.attachment_id
                ))
                .header(header::AUTHORIZATION, bearer(&token))
                .header(header::RANGE, "bytes=0-1023")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        res.headers().get(header::CONTENT_RANGE).unwrap(),
        &format!("bytes 0-1023/{}", big_pdf.len())
    );
    let slice = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(slice.as_ref(), &big_pdf[..1024]);

    // Unsatisfiable range returns 416.
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/sessions/{session}/attachments/{}",
                    pdf_meta.attachment_id
                ))
                .header(header::AUTHORIZATION, bearer(&token))
                .header(header::RANGE, "bytes=99999999-")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::RANGE_NOT_SATISFIABLE);

    // Forced ?download=1 and SVG/HTML always force attachment + sandbox CSP.
    let (st_svg, b_svg) = upload_attachment(
        &app,
        &token,
        session,
        "icon.svg",
        b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>".to_vec(),
    )
    .await;
    assert_eq!(st_svg, StatusCode::OK);
    let svg_meta: SessionAttachment = serde_json::from_slice(&b_svg).unwrap();
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/sessions/{session}/attachments/{}",
                    svg_meta.attachment_id
                ))
                .header(header::AUTHORIZATION, bearer(&token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        res.headers()
            .get(header::CONTENT_DISPOSITION)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("attachment;")
    );
    assert!(
        res.headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("sandbox")
    );

    // Non-owner admin gets 403 Forbidden (no admin bypass).
    let other = mochiba_state::Principal {
        actor_id: ActorId::new(),
        ..fixture.admin.clone()
    };
    fixture
        .server
        .create_user(
            &fixture.admin,
            mochiba_accounts::CreateUser {
                principal: other.clone(),
                username: "other-admin-att".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    let other_token = fixture
        .server
        .issue_token(
            &fixture.admin,
            mochiba_accounts::IssueToken {
                principal: other,
                expires_at: mochiba_state::now() + 3600,
            },
        )
        .await
        .unwrap();
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/sessions/{session}/attachments/{}",
                    pdf_meta.attachment_id
                ))
                .header(header::AUTHORIZATION, bearer(&other_token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // Public POST /filesystem rejects StageAttachment with 403 Forbidden.
    let stage_req = FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: fixture.admin.actor_id,
        session_id: session,
        root_id: "workspace".into(),
        path: ".mochiba-attachments/abcd-file.pdf".into(),
        operation: FilesystemOperation::StageAttachment {
            attachment_id: pdf_meta.attachment_id,
            target_path: ".mochiba-attachments/abcd-file.pdf".into(),
            expected_size: pdf_meta.byte_size,
            expected_sha256: pdf_meta.sha256.clone(),
        },
    };
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/sessions/{session}/filesystem"))
                .header(header::AUTHORIZATION, bearer(&token))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&stage_req).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // Unreferenced draft can be deleted cleanly.
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!(
                    "/api/v1/sessions/{session}/attachments/{}",
                    svg_meta.attachment_id
                ))
                .header(header::AUTHORIZATION, bearer(&token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // Stopped session allows owner GET download, denies POST upload.
    let (doc, mut sess): (_, mochiba_state::SessionRecord) = fixture
        .server
        .document("sessions", &session.to_string())
        .await
        .unwrap();
    sess.status = "stopped".into();
    fixture
        .server
        .save("sessions", &session.to_string(), Some(doc.revision), &sess)
        .await
        .unwrap();

    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/sessions/{session}/attachments/{}",
                    pdf_meta.attachment_id
                ))
                .header(header::AUTHORIZATION, bearer(&token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let (st_stopped, _) =
        upload_attachment(&app, &token, session, "late.txt", b"hi".to_vec()).await;
    assert_eq!(st_stopped, StatusCode::CONFLICT);
}

#[allow(clippy::too_many_lines)]
#[cfg(target_os = "linux")]
#[tokio::test]
async fn messages_staging_chunked_upload_content_stream_and_compaction_end_to_end() {
    let mut fixture = Fixture::new().await;
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();

    let mut profile = fixture.profile.clone();
    profile.workspace_roots = vec![workspace.to_string_lossy().into_owned()];
    profile.allowed_actions = [
        SessionAction::Start,
        SessionAction::Observe,
        SessionAction::SendInput,
        SessionAction::Terminate,
        SessionAction::BrowseFiles,
        SessionAction::CreateFiles,
        SessionAction::WriteFiles,
        SessionAction::DeleteFiles,
    ]
    .into();
    fixture
        .server
        .put_profile(&fixture.admin, Some(1), profile.clone())
        .await
        .unwrap();
    fixture.profile = profile.clone();

    let runner = fixture.enroll("att-e2e").await;
    let wrong_runner = fixture.enroll("wrong-machine").await;

    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([profile.id])
        .allowed_actions(profile.allowed_actions.clone())
        .build()
        .unwrap();
    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(StubDriver::new(HarnessKind::Claude)))
        .unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
        .unwrap();
    let manager = Arc::new(
        SessionManager::new(policy, drivers, backends, root.path().join("sessions"))
            .unwrap()
            .with_session_attachments(Arc::new(GrpcAttachments(runner.connector()))),
    );
    let control = ControlLoop::new(
        Arc::new(runner.connector()),
        manager.clone(),
        ControlLoopConfig {
            heartbeat: Heartbeat {
                runtime_backend: None,
                runtime_report: None,
                workspace_git_origins: Vec::new(),
                is_workspace_git_credentials_available: false,
                is_workspace_git_ssh_known_hosts_available: false,
                supports_staged_git_workspaces: false,
                shared_storage_roots: std::collections::BTreeMap::new(),
                orchestrator_id: runner.id.clone(),
                version: "test".into(),
                capabilities: BTreeSet::new(),
                acp_agents: Vec::new(),
                capacity: 8,
            },
            heartbeat_interval: Duration::from_secs(1),
            reconnect_delay: Duration::from_millis(50),
            max_pending_events: 16,
            max_pending_bytes: 1024 * 1024,
        },
    )
    .unwrap()
    .with_session_attachments(Arc::new(GrpcAttachments(runner.connector())));

    let (stop, rx) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(async move { control.run(rx).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while fixture.machine(&runner.id).await.connection_id.is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    let mut start = fixture.start();
    start.request.workspace = workspace.to_string_lossy().into_owned();
    let session = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while manager.session_count().await == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    let token = admin_token(&fixture).await;
    let app = mochiba_router::router(fixture.server.clone());

    // 1. Upload 5 large raster PNGs (>160 KiB) + 1 PDF.
    let big_png = large_png(700, 700);
    let mut ids = Vec::new();
    for idx in 0..5 {
        let (st, b) = upload_attachment(
            &app,
            &token,
            session,
            &format!("img-{idx}.png"),
            big_png.clone(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let meta: SessionAttachment = serde_json::from_slice(&b).unwrap();
        assert!(meta.has_preview);
        ids.push(meta.attachment_id);
    }
    let pdf_bytes = b"%PDF-1.7\n%end-to-end-test\n".to_vec();
    let (st, b) = upload_attachment(&app, &token, session, "spec.pdf", pdf_bytes.clone()).await;
    assert_eq!(st, StatusCode::OK);
    let pdf_meta: SessionAttachment = serde_json::from_slice(&b).unwrap();
    ids.push(pdf_meta.attachment_id);

    // Wrong machine cannot pull attachment over mTLS gRPC.
    assert!(
        wrong_runner
            .connector()
            .fetch_session_attachment_chunk(session, pdf_meta.attachment_id, 0)
            .await
            .is_err()
    );
    // Out-of-bounds offset rejected over mTLS gRPC.
    assert!(
        runner
            .connector()
            .fetch_session_attachment_chunk(session, pdf_meta.attachment_id, 999_999)
            .await
            .is_err()
    );

    // 2. Submit message omitting `image_ids` with all 6 attachment_ids.
    let cmd_id = CommandId::new();
    let turn_id = TurnId::new();
    let payload = serde_json::json!({
        "command_id": cmd_id,
        "turn_id": turn_id,
        "text": "Review these files",
        "attachment_ids": ids,
    });
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/sessions/{session}/messages"))
                .header(header::AUTHORIZATION, bearer(&token))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&payload).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // Idempotent retry with identical payload returns 200; mutated attachment_ids returns 409.
    let res_retry = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/sessions/{session}/messages"))
                .header(header::AUTHORIZATION, bearer(&token))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&payload).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_retry.status(), StatusCode::OK);

    let mutated = serde_json::json!({
        "command_id": cmd_id,
        "turn_id": turn_id,
        "text": "Review these files",
        "attachment_ids": [pdf_meta.attachment_id],
    });
    let res_conflict = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/sessions/{session}/messages"))
                .header(header::AUTHORIZATION, bearer(&token))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&mutated).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_conflict.status(), StatusCode::CONFLICT);

    // 101 attachment_ids rejected.
    let too_many: Vec<RequestId> = (0..101).map(|_| RequestId::new()).collect();
    let res_101 = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/sessions/{session}/messages"))
                .header(header::AUTHORIZATION, bearer(&token))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "command_id": CommandId::new(),
                        "turn_id": TurnId::new(),
                        "text": "too many",
                        "attachment_ids": too_many,
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_101.status(), StatusCode::BAD_REQUEST);

    // Verify UserMessage.attachments persisted and staged files exist on disk!
    let res_msgs = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/sessions/{session}/messages"))
                .header(header::AUTHORIZATION, bearer(&token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_msgs.status(), StatusCode::OK);
    let page: MessagePage =
        serde_json::from_slice(&res_msgs.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(page.items.len(), 1);
    // Attachment-backed previews are excluded from legacy `images` to prevent duplicate 404 thumbnails.
    assert_eq!(page.items[0].images.len(), 0);
    assert_eq!(page.items[0].attachments.len(), 6);
    assert!(page.items[0].text.contains("[Attached files in workspace]"));
    let pdf_staged = page.items[0]
        .attachments
        .iter()
        .find(|a| a.attachment_id == pdf_meta.attachment_id)
        .unwrap()
        .staged_path
        .clone()
        .unwrap();
    assert_eq!(
        std::fs::read(workspace.join(&pdf_staged)).unwrap(),
        pdf_bytes
    );

    // 2b. Message with 4 large preview images + large text/staged manifest near 900 KiB spills cleanly instead of returning 400.
    let big_body = "x".repeat(220 * 1024);
    let spill_payload = serde_json::json!({
        "command_id": CommandId::new(),
        "turn_id": TurnId::new(),
        "text": big_body,
        "attachment_ids": ids,
    });
    let res_spill = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/sessions/{session}/messages"))
                .header(header::AUTHORIZATION, bearer(&token))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&spill_payload).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_spill.status(), StatusCode::OK);

    // 3. Multi-chunk (> 256 KiB) workspace upload using ?wait_ms=2000 long-polling + WriteChunk compaction!
    let mut big_ws_pdf = b"%PDF-1.7\n".to_vec();
    big_ws_pdf.resize(300 * 1024, b'Z');
    let big_sha = sha256_hex(&big_ws_pdf);
    let upload_id = RequestId::new();

    let submit_and_wait = |req: FilesystemRequest| {
        let app = app.clone();
        let token = token.clone();
        async move {
            let req_id = req.request_id;
            let res = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!("/api/v1/sessions/{session}/filesystem"))
                        .header(header::AUTHORIZATION, bearer(&token))
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(serde_json::to_vec(&req).unwrap()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            let res = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!(
                            "/api/v1/sessions/{session}/filesystem/{req_id}?wait_ms=2000"
                        ))
                        .header(header::AUTHORIZATION, bearer(&token))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            serde_json::from_slice::<FilesystemRecord>(
                &res.into_body().collect().await.unwrap().to_bytes(),
            )
            .unwrap()
        }
    };

    let begin_rec = submit_and_wait(FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: fixture.admin.actor_id,
        session_id: session,
        root_id: "workspace".into(),
        path: "big.pdf".into(),
        operation: FilesystemOperation::BeginUpload {
            upload_id,
            total_size: big_ws_pdf.len() as u64,
            expected_sha256: big_sha.clone(),
            expected_version: None,
        },
    })
    .await;
    assert!(matches!(
        begin_rec.outcome,
        Some(FilesystemOutcome::Success {
            response: FilesystemResponse::UploadStarted { .. }
        })
    ));

    let first_chunk_req = FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: fixture.admin.actor_id,
        session_id: session,
        root_id: "workspace".into(),
        path: "big.pdf".into(),
        operation: FilesystemOperation::WriteChunk {
            upload_id,
            offset: 0,
            is_overwrite: false,
            data_base64: STANDARD.encode(&big_ws_pdf[..200_000]),
        },
    };
    let c1 = submit_and_wait(first_chunk_req.clone()).await;
    assert!(matches!(
        c1.outcome,
        Some(FilesystemOutcome::Success {
            response: FilesystemResponse::ChunkWritten {
                bytes_written: 200_000,
                ..
            }
        })
    ));

    // Verify WriteChunk payload was compacted out of store, yet identical retry succeeds and mutated retry returns 409!
    let stored_c1 = fixture
        .server
        .store
        .get(
            "filesystem_requests",
            &first_chunk_req.request_id.to_string(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored_c1.value["request"]["operation"]["data_base64"], "");
    let retry_c1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/sessions/{session}/filesystem"))
                .header(header::AUTHORIZATION, bearer(&token))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&first_chunk_req).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(retry_c1.status(), StatusCode::OK);

    let mut bad_retry = first_chunk_req.clone();
    bad_retry.operation = FilesystemOperation::WriteChunk {
        upload_id,
        offset: 0,
        is_overwrite: false,
        data_base64: STANDARD.encode(b"tampered"),
    };
    let res_bad_retry = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/sessions/{session}/filesystem"))
                .header(header::AUTHORIZATION, bearer(&token))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&bad_retry).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_bad_retry.status(), StatusCode::CONFLICT);

    let c2 = submit_and_wait(FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: fixture.admin.actor_id,
        session_id: session,
        root_id: "workspace".into(),
        path: "big.pdf".into(),
        operation: FilesystemOperation::WriteChunk {
            upload_id,
            offset: 200_000,
            is_overwrite: false,
            data_base64: STANDARD.encode(&big_ws_pdf[200_000..]),
        },
    })
    .await;
    assert!(matches!(
        c2.outcome,
        Some(FilesystemOutcome::Success {
            response: FilesystemResponse::ChunkWritten { .. }
        })
    ));

    let commit_rec = submit_and_wait(FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: fixture.admin.actor_id,
        session_id: session,
        root_id: "workspace".into(),
        path: "big.pdf".into(),
        operation: FilesystemOperation::CommitUpload {
            upload_id,
            is_overwrite: false,
            expected_sha256: big_sha.clone(),
        },
    })
    .await;
    assert!(matches!(
        commit_rec.outcome,
        Some(FilesystemOutcome::Success {
            response: FilesystemResponse::UploadCommitted { ref sha256, .. }
        }) if sha256 == &big_sha
    ));
    assert_eq!(
        std::fs::read(workspace.join("big.pdf")).unwrap(),
        big_ws_pdf
    );

    // 4. ReadChunk stays readable via GET /filesystem/{req}, then compacts after delivery!
    let rc_id = RequestId::new();
    let rc_rec = submit_and_wait(FilesystemRequest {
        request_id: rc_id,
        actor_id: fixture.admin.actor_id,
        session_id: session,
        root_id: "workspace".into(),
        path: "big.pdf".into(),
        operation: FilesystemOperation::ReadChunk {
            offset: 0,
            length: 1024,
        },
    })
    .await;
    let Some(FilesystemOutcome::Success {
        response: FilesystemResponse::ReadChunk { data_base64, .. },
    }) = rc_rec.outcome
    else {
        panic!("expected ReadChunk");
    };
    assert_eq!(STANDARD.decode(data_base64).unwrap(), &big_ws_pdf[..1024]);
    let compacted_rc = fixture
        .server
        .store
        .get("filesystem_requests", &rc_id.to_string())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(compacted_rc.value["outcome"]["status"], "failed");
    assert_eq!(compacted_rc.value["outcome"]["reason"], "expired");

    // 5. GET /filesystem/content streams multi-chunk PDF with Range + inline PDF CSP (no sandbox)!
    let res_full = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/sessions/{session}/filesystem/content?path=big.pdf"
                ))
                .header(header::AUTHORIZATION, bearer(&token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_full.status(), StatusCode::OK);
    let csp = res_full
        .headers()
        .get(header::CONTENT_SECURITY_POLICY)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(!csp.contains("sandbox"));
    assert!(csp.contains("object-src 'self'"));
    let full_bytes = res_full.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(full_bytes.as_ref(), big_ws_pdf.as_slice());

    let res_range = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/sessions/{session}/filesystem/content?path=big.pdf"
                ))
                .header(header::AUTHORIZATION, bearer(&token))
                .header(header::RANGE, "bytes=100-599")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_range.status(), StatusCode::PARTIAL_CONTENT);
    assert!(
        !res_range
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("sandbox")
    );
    let range_bytes = res_range.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(range_bytes.as_ref(), &big_ws_pdf[100..600]);

    let _ = stop.send(true);
    let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
}
