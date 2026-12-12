use axum::{
    Router,
    body::Body,
    http::{Request, Response, StatusCode},
};
use gatehouse_conversation::{AgentTarget, Conversation, ConversationChild};
use gatehouse_wire::{
    ActorId, ApprovalPolicy, CommandEnvelope, CommandId, EventEnvelope, ExecutionTarget,
    HarnessCommand, HarnessEvent, HarnessKind, HarnessOptions, ProfileId, RequestId,
    RuntimeConstraints, SessionAction, SessionId, SessionIdentity, SessionStatus,
    StartSessionEnvelope, StartSessionRequest, TerminalEnvelope, TerminalEvent, TerminalOperation,
    TerminalRequest, TurnId,
};
use http_body_util::BodyExt as _;
use mochiba_accounts::{
    ApiTokens as _, ChangePassword, CreateUser, IssueToken, Login, PasswordChange as _,
    UserAccounts as _,
};
use mochiba_gateway::MachineStream as _;
use mochiba_session_commands::SessionCommands as _;
use mochiba_session_events::SessionIngest as _;
use mochiba_sessions::{SessionPolicy as _, SessionPreparation as _, message_projection};
use mochiba_state::{
    Gatehouse, Machine, Principal, Profile, SessionRecord, digest, now,
    streams::MAX_STREAMS_PER_ACTOR, terminal::Buffer,
};
use mochiba_terminal::TerminalConnections as _;
use mochiba_testkit::{fixture, send};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    time::Duration,
};
use tower::ServiceExt as _;

#[derive(Debug, Clone)]
struct SseFrame {
    event: String,
    id: Option<String>,
    data: Value,
}

/// Minimal offline SSE frame reader over an Axum streaming response body.
struct SseStream {
    body: Body,
    buf: String,
    queued: VecDeque<SseFrame>,
}

impl SseStream {
    fn new(body: Body) -> Self {
        Self {
            body,
            buf: String::new(),
            queued: VecDeque::new(),
        }
    }

    async fn next_frame(&mut self) -> Option<SseFrame> {
        loop {
            if let Some(frame) = self.queued.pop_front() {
                return Some(frame);
            }
            let frame = self.body.frame().await?;
            let chunk = frame.ok()?.into_data().ok()?;
            self.buf.push_str(&String::from_utf8_lossy(&chunk));
            self.drain_complete_frames();
        }
    }

    async fn next_frame_timeout(&mut self, timeout: Duration) -> Option<SseFrame> {
        tokio::time::timeout(timeout, self.next_frame())
            .await
            .expect("timed out waiting for SSE frame")
    }

    fn drain_complete_frames(&mut self) {
        let normalized = self.buf.replace("\r\n", "\n");
        self.buf = normalized;
        while let Some(pos) = self.buf.find("\n\n") {
            let block = self.buf[..pos].to_owned();
            self.buf.drain(..pos + 2);
            if let Some(parsed) = parse_sse_block(&block) {
                self.queued.push_back(parsed);
            }
        }
    }
}

fn parse_sse_block(block: &str) -> Option<SseFrame> {
    let mut event = None;
    let mut id = None;
    let mut data_lines = Vec::new();
    for line in block.lines() {
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        if let Some(val) = line.strip_prefix("event:") {
            event = Some(val.trim_start().to_owned());
        } else if let Some(val) = line.strip_prefix("id:") {
            id = Some(val.trim_start().to_owned());
        } else if let Some(val) = line.strip_prefix("data:") {
            data_lines.push(val.trim_start().to_owned());
        }
    }
    if data_lines.is_empty() {
        return None;
    }
    let raw_data = data_lines.join("\n");
    let data = serde_json::from_str(&raw_data).unwrap_or(Value::String(raw_data));
    Some(SseFrame {
        event: event.unwrap_or_else(|| "message".into()),
        id,
        data,
    })
}

async fn open_sse(router: &Router, uri: &str, headers: &[(&str, &str)]) -> Response<Body> {
    let mut builder = Request::builder().method("GET").uri(uri);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    router
        .clone()
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

fn test_profile(with_terminal: bool, enabled: bool) -> Profile {
    let mut actions: BTreeSet<SessionAction> = [
        SessionAction::Start,
        SessionAction::SendInput,
        SessionAction::Terminate,
    ]
    .into();
    if with_terminal {
        actions.insert(SessionAction::Terminal);
    }
    Profile {
        id: ProfileId::new(),
        name: "stream-profile".into(),
        harnesses: [HarnessKind::Claude].into(),
        workspace_roots: vec!["/workspace".into()],
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        runtime: RuntimeConstraints::default(),
        enabled,
        max_sessions: 8,
        allowed_actions: actions,
        approval_policies: [ApprovalPolicy::Untrusted].into(),
        skill_ids: BTreeSet::new(),
        tunnel_ids: BTreeSet::new(),
        allowed_mcp_server_ids: BTreeSet::new(),
        acp_agent_ids: BTreeSet::new(),
        secret_bindings: Vec::new(),
        assets: Vec::new(),
        agent_tools: gatehouse_wire::AgentToolPolicy::default(),
    }
}

async fn seed_machine(
    server: &Gatehouse,
    machine_id: &str,
    profile_id: ProfileId,
) -> (RequestId, RequestId) {
    let connection_id = RequestId::new();
    let runtime_epoch = RequestId::new();
    let machine = Machine {
        runtime_backend: None,
        runtime_report: None,
        workspace_git_origins: Vec::new(),
        is_workspace_git_credentials_available: false,
        is_workspace_git_ssh_known_hosts_available: false,
        supports_staged_git_workspaces: false,
        shared_storage_roots: BTreeMap::new(),
        acp_agents: Vec::new(),
        id: machine_id.into(),
        profile_id,
        deployment_id: None,
        fingerprint: "fp-test".into(),
        expires_at: now() + 3600,
        is_revoked: false,
        is_draining: false,
        last_heartbeat: now(),
        runtime_epoch: Some(runtime_epoch),
        connection_id: Some(connection_id),
        capacity: 4,
        capabilities: BTreeSet::new(),
        next_assignment: 0,
        acknowledged_assignment: 0,
        received_events: 0,
    };
    server
        .save("machines", machine_id, None, &machine)
        .await
        .unwrap();
    server
        .connections
        .lock()
        .await
        .insert(machine_id.into(), connection_id);
    (connection_id, runtime_epoch)
}

async fn seed_session(
    server: &Gatehouse,
    owner: ActorId,
    profile: &Profile,
    machine_id: &str,
    status: &str,
) -> SessionRecord {
    let id = SessionId::new();
    let start = StartSessionEnvelope {
        actor_id: owner,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: id,
            owner_id: owner,
            profile_id: profile.id,
            harness: HarnessKind::Claude,
            workspace: "/workspace".into(),
            execution: profile.execution.clone(),
            options: HarnessOptions::default(),
            assets: Vec::new(),
            allowed_actions: profile.allowed_actions.clone(),
        },
    };
    let record = SessionRecord {
        id,
        owner_id: owner,
        machine_id: machine_id.into(),
        start,
        status: status.into(),
        last_sequence: 0,
        last_worker_sequence: None,
        started_runtime_epoch: None,
        failure_reason: None,
        credential_requests: Vec::new(),
        profile_credential_requests: Vec::new(),
        remote_assets: Vec::new(),
        remote_asset_credential_requests: Vec::new(),
        external_mcp_servers: Vec::new(),
        external_mcp_credential_requests: Vec::new(),
        inline_catalog_asset_count: 0,
        revocation_pending: false,
        revocation_reason: None,
        pending_network_prompts: BTreeSet::new(),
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
        .save("sessions", &id.to_string(), None, &record)
        .await
        .unwrap();
    record
}

async fn seed_terminal(
    server: &Gatehouse,
    owner: ActorId,
    session_id: SessionId,
    machine_id: &str,
    connection_id: RequestId,
    chunks: &[Vec<u8>],
) -> RequestId {
    let terminal_id = RequestId::new();
    let req = TerminalRequest {
        session_id,
        terminal_id,
        request_id: terminal_id,
        actor_id: owner,
        operation: TerminalOperation::Open {
            columns: 80,
            rows: 24,
        },
    };
    let mut buffer = Buffer::new(&req, machine_id.into(), connection_id);
    for (idx, data) in chunks.iter().enumerate() {
        assert!(buffer.history.append((idx + 1) as u64, data.clone()));
    }
    server
        .terminals
        .lock()
        .await
        .buffers
        .insert(terminal_id, buffer);
    terminal_id
}

async fn create_non_admin_user(
    server: &Gatehouse,
    admin: &Principal,
    username: &str,
    password: Option<&str>,
    profiles: BTreeSet<ProfileId>,
) -> (Principal, String) {
    let actor_id = ActorId::new();
    let principal = Principal {
        actor_id,
        is_admin: false,
        profiles,
        targets: ["local".to_owned()].into(),
    };
    server
        .create_user(
            admin,
            CreateUser {
                principal: principal.clone(),
                username: username.into(),
                password: password.map(str::to_owned),
            },
        )
        .await
        .unwrap();
    let token = server
        .issue_token(
            admin,
            IssueToken {
                principal: principal.clone(),
                expires_at: now() + 3600,
            },
        )
        .await
        .unwrap();
    (principal, token)
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn sse_auth_and_input_validation() {
    let (_dir, server, admin, admin_token) = fixture().await;
    let profile = test_profile(true, true);
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let (conn, _) = seed_machine(&server, "m-auth", profile.id).await;
    let session = seed_session(&server, admin.actor_id, &profile, "m-auth", "running").await;
    let tid = seed_terminal(
        &server,
        admin.actor_id,
        session.id,
        "m-auth",
        conn,
        &[b"line1\n".to_vec(), b"line2\n".to_vec()],
    )
    .await;
    let router = mochiba_router::router(server.clone());

    // Unauthenticated requests to all 3 SSE endpoints return 401.
    for uri in [
        "/api/v1/sessions/stream".to_owned(),
        format!("/api/v1/sessions/{}/stream", session.id),
        format!("/api/v1/sessions/{}/terminals/{tid}/stream", session.id),
    ] {
        assert_eq!(
            open_sse(&router, &uri, &[]).await.status(),
            StatusCode::UNAUTHORIZED
        );
    }

    // Bearer tokens outside 32..=256 bytes return 401.
    let too_short = "Bearer short-token";
    let too_long = format!("Bearer {}", "a".repeat(257));
    for auth in [too_short, too_long.as_str()] {
        let resp = open_sse(
            &router,
            "/api/v1/sessions/stream",
            &[("authorization", auth)],
        )
        .await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    // Non-owner returns 403 on session and terminal streams before opening SSE.
    let (_other, other_token) =
        create_non_admin_user(&server, &admin, "otheruser", None, [profile.id].into()).await;
    let other_bearer = format!("Bearer {other_token}");
    assert_eq!(
        open_sse(
            &router,
            &format!("/api/v1/sessions/{}/stream", session.id),
            &[("authorization", &other_bearer)],
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        open_sse(
            &router,
            &format!("/api/v1/sessions/{}/terminals/{tid}/stream", session.id),
            &[("authorization", &other_bearer)],
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );

    // Profile lacking SessionAction::Terminal returns 403 on terminal stream.
    let no_term_profile = test_profile(false, true);
    server
        .put_profile(&admin, None, no_term_profile.clone())
        .await
        .unwrap();
    let (conn2, _) = seed_machine(&server, "m-noterm", no_term_profile.id).await;
    let no_term_session = seed_session(
        &server,
        admin.actor_id,
        &no_term_profile,
        "m-noterm",
        "running",
    )
    .await;
    let no_term_tid = seed_terminal(
        &server,
        admin.actor_id,
        no_term_session.id,
        "m-noterm",
        conn2,
        &[b"x".to_vec()],
    )
    .await;
    let admin_bearer = format!("Bearer {admin_token}");
    assert_eq!(
        open_sse(
            &router,
            &format!(
                "/api/v1/sessions/{}/terminals/{no_term_tid}/stream",
                no_term_session.id
            ),
            &[("authorization", &admin_bearer)],
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );

    // Disabled profile returns 403 on terminal stream.
    let disabled_profile = test_profile(true, false);
    server
        .put_profile(&admin, None, disabled_profile.clone())
        .await
        .unwrap();
    let (conn3, _) = seed_machine(&server, "m-dis", disabled_profile.id).await;
    let dis_session = seed_session(
        &server,
        admin.actor_id,
        &disabled_profile,
        "m-dis",
        "running",
    )
    .await;
    let dis_tid = seed_terminal(
        &server,
        admin.actor_id,
        dis_session.id,
        "m-dis",
        conn3,
        &[b"x".to_vec()],
    )
    .await;
    assert_eq!(
        open_sse(
            &router,
            &format!(
                "/api/v1/sessions/{}/terminals/{dis_tid}/stream",
                dis_session.id
            ),
            &[("authorization", &admin_bearer)],
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );

    // Malformed Last-Event-ID returns 400 on session and terminal streams.
    assert_eq!(
        open_sse(
            &router,
            &format!("/api/v1/sessions/{}/stream", session.id),
            &[
                ("authorization", &admin_bearer),
                ("last-event-id", "e:10,bad:2"),
            ],
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        open_sse(
            &router,
            &format!("/api/v1/sessions/{}/terminals/{tid}/stream", session.id),
            &[("authorization", &admin_bearer), ("last-event-id", "e:1")],
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );

    // Terminal stream with after > history.latest returns 400 before 200.
    assert_eq!(
        open_sse(
            &router,
            &format!(
                "/api/v1/sessions/{}/terminals/{tid}/stream?after=99",
                session.id
            ),
            &[("authorization", &admin_bearer)],
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(server.streams.active_streams_global(), 0);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn session_stream_composite_cursor_multipage_catchup_and_live_push() {
    let (_dir, server, admin, token) = fixture().await;
    let profile = test_profile(true, true);
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let (conn, _) = seed_machine(&server, "m-sess", profile.id).await;
    let session = seed_session(&server, admin.actor_id, &profile, "m-sess", "running").await;

    // Seed 125 events across 2 pages (> 100) via ingest.
    let turn = TurnId::new();
    for seq in 1..=125_u64 {
        let ev = EventEnvelope {
            session_id: session.id,
            sequence: seq,
            emitted_at_unix_ms: 1_000 + seq,
            event: HarnessEvent::TextDelta {
                turn_id: turn,
                text: format!("chunk-{seq}"),
            },
        };
        server.ingest("m-sess", conn, seq, ev).await.unwrap();
    }

    // Seed 6 user messages across 2 pages (> 4) via message_projection.
    for msg_seq in 1..=6_u64 {
        let env = CommandEnvelope {
            session_id: session.id,
            actor_id: admin.actor_id,
            command_id: CommandId::new(),
            command: HarnessCommand::SendMessage {
                turn_id: TurnId::new(),
                text: format!("msg-{msg_seq}"),
            },
        };
        let change = message_projection(&env, "m-sess", msg_seq, Vec::new())
            .unwrap()
            .unwrap();
        server.store.apply(vec![change]).await.unwrap();
    }
    // Sync machine.next_assignment to 6 so subsequent live commands start at 7.
    let (mdoc, mut machine): (_, Machine) = server.document("machines", "m-sess").await.unwrap();
    machine.next_assignment = 6;
    machine.acknowledged_assignment = 6;
    server
        .save("machines", "m-sess", Some(mdoc.revision), &machine)
        .await
        .unwrap();

    let router = mochiba_router::router(server.clone());
    let bearer = format!("Bearer {token}");

    // Full initial multi-page catch-up.
    let resp = open_sse(
        &router,
        &format!("/api/v1/sessions/{}/stream", session.id),
        &[("authorization", &bearer)],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(
        resp.headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("text/event-stream")
    );
    assert_eq!(resp.headers().get("x-accel-buffering").unwrap(), "no");
    assert_eq!(resp.headers().get("cache-control").unwrap(), "no-store");

    let mut sse = SseStream::new(resp.into_body());
    for seq in 1..=125_u64 {
        let frame = sse
            .next_frame_timeout(Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(frame.event, "session_event");
        assert_eq!(frame.id.as_deref(), Some(format!("e:{seq},m:0").as_str()));
        assert_eq!(frame.data["sequence"], json!(seq));
    }
    for msg_seq in 1..=6_u64 {
        let frame = sse
            .next_frame_timeout(Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(frame.event, "message");
        assert_eq!(
            frame.id.as_deref(),
            Some(format!("e:125,m:{msg_seq}").as_str())
        );
        assert_eq!(frame.data["sequence"], json!(msg_seq));
    }
    drop(sse);

    // Reconnect with composite Last-Event-ID: e:100,m:4; neither cursor clobbers the other.
    let resp = open_sse(
        &router,
        &format!("/api/v1/sessions/{}/stream", session.id),
        &[("authorization", &bearer), ("last-event-id", "e:100,m:4")],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mut sse = SseStream::new(resp.into_body());
    for seq in 101..=125_u64 {
        let frame = sse
            .next_frame_timeout(Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(frame.event, "session_event");
        assert_eq!(frame.id.as_deref(), Some(format!("e:{seq},m:4").as_str()));
    }
    for msg_seq in 5..=6_u64 {
        let frame = sse
            .next_frame_timeout(Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(frame.event, "message");
        assert_eq!(
            frame.id.as_deref(),
            Some(format!("e:125,m:{msg_seq}").as_str())
        );
    }

    // Live push: event, message, message_status, and session_status.
    let live_ev = EventEnvelope {
        session_id: session.id,
        sequence: 126,
        emitted_at_unix_ms: 2_000,
        event: HarnessEvent::Status {
            status: SessionStatus::Ready,
        },
    };
    server.ingest("m-sess", conn, 126, live_ev).await.unwrap();
    let f1 = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(f1.event, "session_event");
    assert_eq!(f1.id.as_deref(), Some("e:126,m:6"));
    let f2 = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(f2.event, "session_status");
    assert_eq!(f2.data["status"], json!("ready"));
    assert_eq!(f2.data["last_sequence"], json!(126));

    let cmd_id = CommandId::new();
    server
        .command(
            &admin,
            CommandEnvelope {
                session_id: session.id,
                actor_id: admin.actor_id,
                command_id: cmd_id,
                command: HarnessCommand::SendMessage {
                    turn_id: TurnId::new(),
                    text: "live message".into(),
                },
            },
        )
        .await
        .unwrap();
    let f3 = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(f3.event, "message");
    assert_eq!(f3.id.as_deref(), Some("e:126,m:7"));
    assert_eq!(f3.data["text"], json!("live message"));

    server
        .assignment_result("m-sess", conn, 7, true, None)
        .await
        .unwrap();
    let f4 = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(f4.event, "message_status");
    assert_eq!(f4.data["sequence"], json!(7));
    assert_eq!(f4.data["command_id"], json!(cmd_id));
    assert_eq!(f4.data["delivery_status"], json!("accepted"));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn catalog_stream_owner_isolation_and_root_normalization() {
    let (_dir, server, admin, _) = fixture().await;
    let profile = test_profile(true, true);
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let (owner_a, token_a) =
        create_non_admin_user(&server, &admin, "ownera", None, [profile.id].into()).await;
    let (owner_b, token_b) =
        create_non_admin_user(&server, &admin, "ownerb", None, [profile.id].into()).await;
    let (conn, _) = seed_machine(&server, "m-cat", profile.id).await;

    let session_a = seed_session(&server, owner_a.actor_id, &profile, "m-cat", "running").await;
    let session_b = seed_session(&server, owner_b.actor_id, &profile, "m-cat", "running").await;
    let preparing_a = seed_session(&server, owner_a.actor_id, &profile, "m-cat", "preparing").await;
    let child_a = seed_session(&server, owner_a.actor_id, &profile, "m-cat", "running").await;

    // Wire conversation so child_a is the active switched child of root session_a.
    let target = AgentTarget {
        harness: HarnessKind::Claude,
        acp_agent_id: None,
        account_id: None,
        model: None,
    };
    let conversation = Conversation {
        id: session_a.id,
        owner_id: owner_a.actor_id,
        profile_id: profile.id,
        machine_id: "m-cat".into(),
        workspace: "/workspace".into(),
        active_session_id: child_a.id,
        children: vec![
            ConversationChild {
                session_id: session_a.id,
                target: target.clone(),
                acknowledged_cursor: 0,
                last_event_sequence: 0,
                last_message_sequence: 0,
            },
            ConversationChild {
                session_id: child_a.id,
                target,
                acknowledged_cursor: 0,
                last_event_sequence: 0,
                last_message_sequence: 0,
            },
        ],
        history_cursor: 0,
        history_scope: None,
        transition: None,
        last_switch_error: None,
    };
    server
        .save(
            "conversations",
            &session_a.id.to_string(),
            None,
            &conversation,
        )
        .await
        .unwrap();
    server
        .save(
            "session_conversations",
            &session_a.id.to_string(),
            None,
            &session_a.id,
        )
        .await
        .unwrap();
    server
        .save(
            "session_conversations",
            &child_a.id.to_string(),
            None,
            &session_a.id,
        )
        .await
        .unwrap();

    let router = mochiba_router::router(server.clone());
    let bearer_a = format!("Bearer {token_a}");
    let bearer_b = format!("Bearer {token_b}");
    let resp = open_sse(
        &router,
        "/api/v1/sessions/stream",
        &[("authorization", &bearer_a)],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mut sse = SseStream::new(resp.into_body());

    // Mutate owner_b's session: owner_a must NOT receive anything.
    let (status, _, _) = send(
        router.clone(),
        "PATCH",
        &format!("/api/v1/sessions/{}/metadata", session_b.id),
        &[("authorization", bearer_b.as_str())],
        json!({"expected_revision": 0, "title": "Secret B", "archived": false}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Mutate owner_a's metadata -> first frame must be owner_a's upsert (never owner_b's).
    let (status, _, _) = send(
        router.clone(),
        "PATCH",
        &format!("/api/v1/sessions/{}/metadata", session_a.id),
        &[("authorization", bearer_a.as_str())],
        json!({"expected_revision": 0, "title": "Root A", "archived": false}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let frame = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(frame.event, "catalog_upsert");
    assert_eq!(frame.id.as_deref(), Some("c:1"));
    assert_eq!(frame.data["id"], json!(session_a.id.to_string()));
    assert_eq!(frame.data["value"]["title"], json!("Root A"));

    // Fail prepared session -> emits catalog_upsert with status "failed".
    server.fail_prepared_session(&preparing_a, 1).await.unwrap();
    let frame = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(frame.event, "catalog_upsert");
    assert_eq!(frame.data["id"], json!(preparing_a.id.to_string()));
    assert_eq!(frame.data["value"]["status"], json!("failed"));

    // Ingest status change on switched child_a -> normalized to root session_a!
    let ev = EventEnvelope {
        session_id: child_a.id,
        sequence: 1,
        emitted_at_unix_ms: 5_000,
        event: HarnessEvent::Status {
            status: SessionStatus::Completed,
        },
    };
    server.ingest("m-cat", conn, 1, ev).await.unwrap();
    let frame = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(frame.event, "catalog_upsert");
    assert_eq!(frame.data["id"], json!(session_a.id.to_string()));
    assert_eq!(frame.data["value"]["status"], json!("completed"));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn terminal_stream_multipage_catchup_live_output_and_liveness_close() {
    let (_dir, server, admin, token) = fixture().await;
    let profile = test_profile(true, true);
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let (conn, _) = seed_machine(&server, "m-term", profile.id).await;
    let session = seed_session(&server, admin.actor_id, &profile, "m-term", "running").await;

    // Seed 5 chunks of 16 KiB = 80 KiB (> 64 KiB, spanning 3 pages of 32 KiB each).
    let chunks: Vec<Vec<u8>> = (1..=5_u8).map(|b| vec![b'A' + b; 16 * 1024]).collect();
    let tid = seed_terminal(&server, admin.actor_id, session.id, "m-term", conn, &chunks).await;

    let router = mochiba_router::router(server.clone());
    let bearer = format!("Bearer {token}");
    let resp = open_sse(
        &router,
        &format!(
            "/api/v1/sessions/{}/terminals/{tid}/stream?after=1",
            session.id
        ),
        &[("authorization", &bearer)],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mut sse = SseStream::new(resp.into_body());

    // Multi-page catch-up delivers chunks 2..=5 in order, then initial terminal_state.
    for seq in 2..=5_u64 {
        let frame = sse
            .next_frame_timeout(Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(frame.event, "terminal_output");
        assert_eq!(frame.id.as_deref(), Some(seq.to_string().as_str()));
        assert_eq!(frame.data["sequence"], json!(seq));
        assert_eq!(frame.data["bytes"].as_array().unwrap().len(), 16 * 1024);
    }
    let state_frame = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(state_frame.event, "terminal_state");
    assert_eq!(state_frame.data["is_running"], json!(true));
    assert_eq!(state_frame.data["is_closed"], json!(false));
    assert_eq!(state_frame.data["next"], json!(5));

    // Live PTY chunk via terminal_event arrives immediately.
    server
        .terminal_event(
            "m-term",
            conn,
            TerminalEnvelope {
                session_id: session.id,
                terminal_id: tid,
                event: TerminalEvent::Output {
                    sequence: 6,
                    bytes: b"live-pty".to_vec(),
                },
            },
        )
        .await
        .unwrap();
    let live = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(live.event, "terminal_output");
    assert_eq!(live.id.as_deref(), Some("6"));
    assert_eq!(live.data["sequence"], json!(6));

    // Disconnecting machine closes terminal, emits terminal_state (is_closed: true) and clean EOF.
    server.disconnect_terminals("m-term", conn).await;
    let closed = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(closed.event, "terminal_state");
    assert_eq!(closed.data["is_closed"], json!(true));
    assert_eq!(closed.data["is_running"], json!(false));
    assert!(
        sse.next_frame_timeout(Duration::from_secs(2))
            .await
            .is_none(),
        "expected clean EOF after terminal closed"
    );

    // Revoking machine closes a second terminal on SSE open via touch_terminal liveness parity.
    let tid_revoked = seed_terminal(
        &server,
        admin.actor_id,
        session.id,
        "m-term",
        conn,
        &[b"tail".to_vec()],
    )
    .await;
    let (mdoc, mut machine): (_, Machine) = server.document("machines", "m-term").await.unwrap();
    machine.is_revoked = true;
    server
        .save("machines", "m-term", Some(mdoc.revision), &machine)
        .await
        .unwrap();
    let resp = open_sse(
        &router,
        &format!(
            "/api/v1/sessions/{}/terminals/{tid_revoked}/stream?after=0",
            session.id
        ),
        &[("authorization", &bearer)],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mut sse = SseStream::new(resp.into_body());
    let tail = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(tail.event, "terminal_output");
    assert_eq!(tail.data["sequence"], json!(1));
    let done = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(done.event, "terminal_state");
    assert_eq!(done.data["is_closed"], json!(true));
    assert!(
        sse.next_frame_timeout(Duration::from_secs(2))
            .await
            .is_none()
    );
}

#[tokio::test]
async fn session_stream_lag_recovery_without_silent_drops() {
    let (_dir, server, admin, token) = fixture().await;
    let profile = test_profile(true, true);
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let (conn, _) = seed_machine(&server, "m-lag", profile.id).await;
    let session = seed_session(&server, admin.actor_id, &profile, "m-lag", "running").await;
    let router = mochiba_router::router(server.clone());
    let bearer = format!("Bearer {token}");

    // Open stream and do not read while publishing 270 events (> 256 broadcast capacity).
    let resp = open_sse(
        &router,
        &format!("/api/v1/sessions/{}/stream", session.id),
        &[("authorization", &bearer)],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mut sse = SseStream::new(resp.into_body());

    let turn = TurnId::new();
    for seq in 1..=270_u64 {
        server
            .ingest(
                "m-lag",
                conn,
                seq,
                EventEnvelope {
                    session_id: session.id,
                    sequence: seq,
                    emitted_at_unix_ms: 10_000 + seq,
                    event: HarnessEvent::TextDelta {
                        turn_id: turn,
                        text: "x".into(),
                    },
                },
            )
            .await
            .unwrap();
    }

    // Resume reading: every sequence 1..=270 must arrive in order with zero drops.
    let mut received_seqs = Vec::new();
    let mut saw_resync = false;
    while received_seqs.len() < 270 || !saw_resync {
        let frame = sse
            .next_frame_timeout(Duration::from_secs(3))
            .await
            .unwrap();
        match frame.event.as_str() {
            "session_event" => {
                received_seqs.push(frame.data["sequence"].as_u64().unwrap());
            }
            "resync" => {
                saw_resync = true;
            }
            "session_status" => {}
            other => panic!("unexpected event {other}"),
        }
    }
    let expected: Vec<u64> = (1..=270).collect();
    assert_eq!(received_seqs, expected);
    assert!(saw_resync);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn active_revocation_refreshed_principal_and_permit_cap() {
    let (_dir, server, admin, admin_token) = fixture().await;
    let profile = test_profile(true, true);
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let (conn, _) = seed_machine(&server, "m-rev", profile.id).await;
    let router = mochiba_router::router(server.clone());

    // 1. Token revocation via revoke_token.
    let (u1, tok1) =
        create_non_admin_user(&server, &admin, "revuser1", None, [profile.id].into()).await;
    let s1 = seed_session(&server, u1.actor_id, &profile, "m-rev", "running").await;
    let resp = open_sse(
        &router,
        &format!("/api/v1/sessions/{}/stream", s1.id),
        &[("authorization", &format!("Bearer {tok1}"))],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mut sse = SseStream::new(resp.into_body());
    server
        .revoke_token(&admin, &digest(tok1.as_bytes()))
        .await
        .unwrap();
    let frame = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(frame.event, "revoked");
    assert_eq!(frame.data["reason"], json!("unauthorized"));
    assert!(
        sse.next_frame_timeout(Duration::from_secs(2))
            .await
            .is_none()
    );
    drop(sse);
    assert_eq!(server.streams.active_streams_global(), 0);

    // 2. Principal grant narrowing via set_user (user stays enabled, loses profile grant on terminal stream).
    let (u2, tok2) =
        create_non_admin_user(&server, &admin, "revuser2", None, [profile.id].into()).await;
    let s2 = seed_session(&server, u2.actor_id, &profile, "m-rev", "running").await;
    let tid2 = seed_terminal(
        &server,
        u2.actor_id,
        s2.id,
        "m-rev",
        conn,
        &[b"hello".to_vec()],
    )
    .await;
    let resp = open_sse(
        &router,
        &format!("/api/v1/sessions/{}/terminals/{tid2}/stream?after=1", s2.id),
        &[("authorization", &format!("Bearer {tok2}"))],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mut sse = SseStream::new(resp.into_body());
    let init = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(init.event, "terminal_state");
    let mut narrowed = u2.clone();
    narrowed.profiles.clear();
    server
        .set_user(&admin, &u2.actor_id.to_string(), 1, narrowed, true)
        .await
        .unwrap();
    let frame = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(frame.event, "revoked");
    assert!(
        sse.next_frame_timeout(Duration::from_secs(2))
            .await
            .is_none()
    );
    drop(sse);

    // 3. Password change bumping auth_epoch revokes active streams.
    let (u3, _) = create_non_admin_user(
        &server,
        &admin,
        "revuser3",
        Some("InitialPass1234!"),
        [profile.id].into(),
    )
    .await;
    let login_tok = server
        .login(Login {
            username: "revuser3".into(),
            password: "InitialPass1234!".into(),
        })
        .await
        .unwrap();
    let resp = open_sse(
        &router,
        "/api/v1/sessions/stream",
        &[("authorization", &format!("Bearer {login_tok}"))],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mut sse = SseStream::new(resp.into_body());
    server
        .change_password(
            &admin,
            &u3.actor_id.to_string(),
            ChangePassword {
                current_password: None,
                new_password: "UpdatedPass5678!".into(),
            },
        )
        .await
        .unwrap();
    let frame = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(frame.event, "revoked");
    assert!(
        sse.next_frame_timeout(Duration::from_secs(2))
            .await
            .is_none()
    );
    drop(sse);

    // 4. Per-actor permit cap (16) -> 17th returns 429, drop one -> next returns 200.
    let admin_bearer = format!("Bearer {admin_token}");
    let mut held = Vec::new();
    for _ in 0..MAX_STREAMS_PER_ACTOR {
        let resp = open_sse(
            &router,
            "/api/v1/sessions/stream",
            &[("authorization", &admin_bearer)],
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        held.push(resp);
    }
    let blocked = open_sse(
        &router,
        "/api/v1/sessions/stream",
        &[("authorization", &admin_bearer)],
    )
    .await;
    assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS);

    held.pop();
    let reopened = open_sse(
        &router,
        "/api/v1/sessions/stream",
        &[("authorization", &admin_bearer)],
    )
    .await;
    assert_eq!(reopened.status(), StatusCode::OK);
    held.push(reopened);
    drop(held);
    assert_eq!(server.streams.active_streams_for_actor(admin.actor_id), 0);
    assert_eq!(server.streams.active_streams_global(), 0);
}

#[tokio::test]
async fn shutdown_drain_closes_open_sse_streams_promptly() {
    let (_dir, server, admin, token) = fixture().await;
    let profile = test_profile(true, true);
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let _ = seed_machine(&server, "m-drain", profile.id).await;
    let session = seed_session(&server, admin.actor_id, &profile, "m-drain", "running").await;
    let router = mochiba_router::router(server.clone());
    let bearer = format!("Bearer {token}");

    let resp1 = open_sse(
        &router,
        &format!("/api/v1/sessions/{}/stream", session.id),
        &[("authorization", &bearer)],
    )
    .await;
    let resp2 = open_sse(
        &router,
        "/api/v1/sessions/stream",
        &[("authorization", &bearer)],
    )
    .await;
    assert_eq!(resp1.status(), StatusCode::OK);
    assert_eq!(resp2.status(), StatusCode::OK);
    let mut s1 = SseStream::new(resp1.into_body());
    let mut s2 = SseStream::new(resp2.into_body());

    server.http.begin_drain();
    assert!(
        s1.next_frame_timeout(Duration::from_secs(1))
            .await
            .is_none()
    );
    assert!(
        s2.next_frame_timeout(Duration::from_secs(1))
            .await
            .is_none()
    );
    drop(s1);
    drop(s2);
    assert_eq!(server.streams.active_streams_global(), 0);
}

#[tokio::test]
async fn rest_polling_endpoints_remain_backwards_compatible() {
    let (_dir, server, admin, token) = fixture().await;
    let profile = test_profile(true, true);
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let (conn, _) = seed_machine(&server, "m-rest", profile.id).await;
    let session = seed_session(&server, admin.actor_id, &profile, "m-rest", "running").await;
    let tid = seed_terminal(
        &server,
        admin.actor_id,
        session.id,
        "m-rest",
        conn,
        &[b"rest-ok".to_vec()],
    )
    .await;
    server
        .ingest(
            "m-rest",
            conn,
            1,
            EventEnvelope {
                session_id: session.id,
                sequence: 1,
                emitted_at_unix_ms: 1_000,
                event: HarnessEvent::TextDelta {
                    turn_id: TurnId::new(),
                    text: "hello".into(),
                },
            },
        )
        .await
        .unwrap();
    let env = CommandEnvelope {
        session_id: session.id,
        actor_id: admin.actor_id,
        command_id: CommandId::new(),
        command: HarnessCommand::SendMessage {
            turn_id: TurnId::new(),
            text: "prompt".into(),
        },
    };
    let change = message_projection(&env, "m-rest", 1, Vec::new())
        .unwrap()
        .unwrap();
    server.store.apply(vec![change]).await.unwrap();

    let router = mochiba_router::router(server);
    let bearer = format!("Bearer {token}");
    let headers = [("authorization", bearer.as_str())];

    let (st, _, events) = send(
        router.clone(),
        "GET",
        &format!("/api/v1/sessions/{}/events?after=0", session.id),
        &headers,
        Value::Null,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(events.as_array().unwrap().len(), 1);

    let (st, _, msgs) = send(
        router.clone(),
        "GET",
        &format!("/api/v1/sessions/{}/messages", session.id),
        &headers,
        Value::Null,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(msgs["items"].as_array().unwrap().len(), 1);

    let (st, _, catalog) = send(
        router.clone(),
        "GET",
        "/api/v1/catalog/sessions",
        &headers,
        Value::Null,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(catalog["items"].as_array().unwrap().len(), 1);

    let (st, _, term) = send(
        router,
        "GET",
        &format!("/api/v1/sessions/{}/terminals/{tid}?after=0", session.id),
        &headers,
        Value::Null,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(term["chunks"].as_array().unwrap().len(), 1);
    assert_eq!(term["next"], json!(1));
}

#[tokio::test]
async fn cookie_auth_and_browser_logout_revokes_active_sse_stream() {
    let (_dir, server, admin, _) = fixture().await;
    let server = server
        .with_browser_origin("https://control.example")
        .unwrap();
    let profile = test_profile(true, true);
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let (user, _) = create_non_admin_user(
        &server,
        &admin,
        "cookieuser",
        Some("CookiePass1234!"),
        [profile.id].into(),
    )
    .await;
    let _ = seed_machine(&server, "m-cookie", profile.id).await;
    let session = seed_session(&server, user.actor_id, &profile, "m-cookie", "running").await;
    let router = mochiba_router::router(server.clone());

    let (status, headers, _) = send(
        router.clone(),
        "POST",
        "/api/v1/browser/login",
        &[("origin", "https://control.example")],
        json!({"username": "cookieuser", "password": "CookiePass1234!"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie = headers
        .get(axum::http::header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let (_, _, me) = send(
        router.clone(),
        "GET",
        "/api/v1/browser/me",
        &[("cookie", cookie)],
        Value::Null,
    )
    .await;
    let csrf = me["csrf_token"].as_str().unwrap();

    let resp = open_sse(
        &router,
        &format!("/api/v1/sessions/{}/stream", session.id),
        &[("cookie", cookie)],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mut sse = SseStream::new(resp.into_body());

    let (logout_status, _, _) = send(
        router,
        "POST",
        "/api/v1/browser/logout",
        &[
            ("cookie", cookie),
            ("origin", "https://control.example"),
            ("x-csrf-token", csrf),
        ],
        Value::Null,
    )
    .await;
    assert_eq!(logout_status, StatusCode::OK);

    let frame = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(frame.event, "revoked");
    assert_eq!(frame.data["reason"], json!("unauthorized"));
    assert!(
        sse.next_frame_timeout(Duration::from_secs(2))
            .await
            .is_none()
    );
    drop(sse);
    assert_eq!(server.streams.active_streams_global(), 0);
}

#[tokio::test]
async fn revocation_and_drain_interrupt_queued_pending_frames_immediately() {
    let (_dir, server, admin, _) = fixture().await;
    let profile = test_profile(true, true);
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let (conn, _) = seed_machine(&server, "m-pend", profile.id).await;
    let (user, tok1) =
        create_non_admin_user(&server, &admin, "penduser", None, [profile.id].into()).await;
    let session = seed_session(&server, user.actor_id, &profile, "m-pend", "running").await;

    let turn = TurnId::new();
    for seq in 1..=50_u64 {
        server
            .ingest(
                "m-pend",
                conn,
                seq,
                EventEnvelope {
                    session_id: session.id,
                    sequence: seq,
                    emitted_at_unix_ms: 1_000 + seq,
                    event: HarnessEvent::TextDelta {
                        turn_id: turn,
                        text: format!("p-{seq}"),
                    },
                },
            )
            .await
            .unwrap();
    }

    let router = mochiba_router::router(server.clone());

    // After reading frame 1 (with 49 frames queued in state.pending), revoking token stops delivery immediately.
    let resp = open_sse(
        &router,
        &format!("/api/v1/sessions/{}/stream", session.id),
        &[("authorization", &format!("Bearer {tok1}"))],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mut sse = SseStream::new(resp.into_body());
    let first = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(first.event, "session_event");
    assert_eq!(first.data["sequence"], json!(1));

    server
        .revoke_token(&admin, &digest(tok1.as_bytes()))
        .await
        .unwrap();
    let next = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(next.event, "revoked");
    assert!(
        sse.next_frame_timeout(Duration::from_secs(2))
            .await
            .is_none()
    );
    drop(sse);

    // Same check for shutdown drain while pending frames are queued.
    let tok2 = server
        .issue_token(
            &admin,
            IssueToken {
                principal: user,
                expires_at: now() + 3600,
            },
        )
        .await
        .unwrap();
    let resp = open_sse(
        &router,
        &format!("/api/v1/sessions/{}/stream", session.id),
        &[("authorization", &format!("Bearer {tok2}"))],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mut sse = SseStream::new(resp.into_body());
    let first = sse
        .next_frame_timeout(Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(first.data["sequence"], json!(1));
    server.http.begin_drain();
    assert!(
        sse.next_frame_timeout(Duration::from_secs(1))
            .await
            .is_none()
    );
}

#[tokio::test]
async fn live_gap_from_cursor_zero_and_message_gap_never_drop_sequences() {
    use mochiba_sessions::message_projection_with_record;
    use mochiba_state::{change, streams::SessionSignal};

    let (_dir, server, admin, token) = fixture().await;
    let profile = test_profile(true, true);
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let _ = seed_machine(&server, "m-gap", profile.id).await;
    let session = seed_session(&server, admin.actor_id, &profile, "m-gap", "running").await;
    let router = mochiba_router::router(server.clone());
    let bearer = format!("Bearer {token}");

    let resp = open_sse(
        &router,
        &format!("/api/v1/sessions/{}/stream", session.id),
        &[("authorization", &bearer)],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mut sse = SseStream::new(resp.into_body());

    // Persist events 1..=3 directly into store, then publish only event 3 while cursor == 0.
    let turn = TurnId::new();
    let mut last_ev = None;
    for seq in 1..=3_u64 {
        let ev = EventEnvelope {
            session_id: session.id,
            sequence: seq,
            emitted_at_unix_ms: 2_000 + seq,
            event: HarnessEvent::TextDelta {
                turn_id: turn,
                text: format!("ev-{seq}"),
            },
        };
        server
            .store
            .apply(vec![
                change(
                    "session_events",
                    &format!("{}-{seq:020}", session.id),
                    None,
                    &ev,
                )
                .unwrap(),
            ])
            .await
            .unwrap();
        last_ev = Some(ev);
    }
    server
        .streams
        .publish_session(session.id, SessionSignal::Event(last_ev.unwrap()));

    for seq in 1..=3_u64 {
        let frame = sse
            .next_frame_timeout(Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(frame.event, "session_event");
        assert_eq!(frame.data["sequence"], json!(seq));
        assert_eq!(frame.id.as_deref(), Some(format!("e:{seq},m:0").as_str()));
    }

    // Persist messages 10 and 15 directly into store, publish only 15 -> both 10 and 15 arrive.
    let mut last_msg = None;
    for msg_seq in [10_u64, 15_u64] {
        let env = CommandEnvelope {
            session_id: session.id,
            actor_id: admin.actor_id,
            command_id: CommandId::new(),
            command: HarnessCommand::SendMessage {
                turn_id: TurnId::new(),
                text: format!("gap-msg-{msg_seq}"),
            },
        };
        let (chg, user_msg) = message_projection_with_record(&env, "m-gap", msg_seq, Vec::new())
            .unwrap()
            .unwrap();
        server.store.apply(vec![chg]).await.unwrap();
        last_msg = Some(user_msg);
    }
    server
        .streams
        .publish_session(session.id, SessionSignal::Message(last_msg.unwrap()));

    for msg_seq in [10_u64, 15_u64] {
        let frame = sse
            .next_frame_timeout(Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(frame.event, "message");
        assert_eq!(frame.data["sequence"], json!(msg_seq));
        assert_eq!(
            frame.id.as_deref(),
            Some(format!("e:3,m:{msg_seq}").as_str())
        );
    }
}
