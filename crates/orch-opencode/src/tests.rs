use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine;
use gatehouse_wire::{
    ApprovalDecision, ExecutionTarget, HarnessCommand, HarnessEvent, HarnessKind, HarnessOptions,
    ProviderSessionId, SessionId, SessionIdentity, SessionStatus, TurnId,
};
use orch_driver::{DriverLaunchContext, HarnessDriver, HarnessSession, ProbeRequest};
use orch_runtime::{BackendKind, EnvironmentValue, ProcessSignal, RuntimeProcessId};
use orch_testkit::{ProcessScript, ScriptedBackend};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

use crate::{OpenCodeConfig, OpenCodeDriver};

const HOLD_SSE: &str = "__hold_open__";

#[tokio::test]
async fn probe_reports_a_valid_semantic_version() {
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(["1.17.7"])],
    ));
    let report = OpenCodeDriver::new("opencode")
        .unwrap()
        .probe(backend.clone(), ProbeRequest::default())
        .await
        .unwrap();
    assert_eq!(report.version.as_deref(), Some("1.17.7"));
    assert_eq!(report.harness, HarnessKind::OpenCode);
    assert_eq!(backend.specs().await[0].arguments, ["--version"]);
}

#[tokio::test]
async fn probe_destroys_the_process_after_invalid_output() {
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(["not-a-version"])],
    ));
    let result = OpenCodeDriver::new("opencode")
        .unwrap()
        .probe(backend.clone(), ProbeRequest::default())
        .await;
    assert!(result.is_err());
    let process_id = RuntimeProcessId::parse("scripted:1").unwrap();
    assert!(backend.signals(&process_id).await.is_none());
}

#[tokio::test]
async fn launch_and_session_commands_are_isolated_and_normalized() {
    let workspace = tempfile::TempDir::new().unwrap();
    let home = tempfile::TempDir::new().unwrap();
    let fake = FakeServer::start(
        workspace.path().to_string_lossy().into_owned(),
        event_stream(),
    )
    .await;
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [listening(fake.address)],
    ));
    let driver = OpenCodeDriver::from_config(test_config()).unwrap();
    let session = driver
        .launch(
            backend.clone(),
            launch_context(workspace.path(), home.path(), None),
        )
        .await
        .unwrap();

    exercise_session(&session).await;

    assert_launch_is_private(&backend).await;
    assert_requests(&fake).await;
    session.ensure_terminated().await.unwrap();
    let process_id = RuntimeProcessId::parse("scripted:1").unwrap();
    assert_eq!(
        backend.signals(&process_id).await.unwrap(),
        vec![ProcessSignal::Terminate]
    );
}

async fn exercise_session(session: &Arc<dyn HarnessSession>) {
    let HarnessEvent::Ready {
        provider_session_id,
        ..
    } = session.next_event().await.unwrap().unwrap()
    else {
        panic!("expected ready event");
    };
    assert_eq!(provider_session_id.as_str(), "ses_test");

    let turn_id = TurnId::new();
    session
        .send(HarnessCommand::SendMessage {
            turn_id,
            text: "build it".to_owned(),
        })
        .await
        .unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::Status {
            status: SessionStatus::Running
        })
    ));
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::TextDelta { text, .. }) if text == "hello"
    ));
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ReasoningDelta { text, .. }) if text == "thinking"
    ));
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ToolStarted { name, .. }) if name == "bash"
    ));
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ToolCompleted {
            is_success: true,
            ..
        })
    ));
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::Usage {
            input_tokens: 11,
            output_tokens: 7,
            ..
        })
    ));
    assert!(
        matches!(session.next_event().await.unwrap(), Some(HarnessEvent::UsageObserved { observation, .. })
        if observation.tokens.input == Some(11) && observation.tokens.reasoning == Some(23)
            && !observation.tokens.is_reasoning_included_in_output && observation.is_final)
    );
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::Status {
            status: SessionStatus::WaitingForApproval
        })
    ));
    let Some(HarnessEvent::ApprovalRequested { request_id, .. }) =
        session.next_event().await.unwrap()
    else {
        panic!("expected approval request");
    };
    session
        .send(HarnessCommand::RespondApproval {
            request_id,
            decision: ApprovalDecision::AllowSession,
        })
        .await
        .unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::TurnCompleted {
            is_success: true,
            ..
        })
    ));
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::Status {
            status: SessionStatus::Ready
        })
    ));
    session.send(HarnessCommand::Interrupt).await.unwrap();
}

#[tokio::test]
async fn resume_looks_up_the_authorized_provider_session_without_creating_one() {
    let workspace = tempfile::TempDir::new().unwrap();
    let home = tempfile::TempDir::new().unwrap();
    let fake = FakeServer::start(
        workspace.path().to_string_lossy().into_owned(),
        String::new(),
    )
    .await;
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [listening(fake.address)],
    ));
    let session = OpenCodeDriver::from_config(test_config())
        .unwrap()
        .launch(
            backend,
            launch_context(
                workspace.path(),
                home.path(),
                Some(ProviderSessionId::parse("ses_test").unwrap()),
            ),
        )
        .await
        .unwrap();
    let paths = fake.paths().await;
    assert!(
        paths
            .iter()
            .any(|path| path.starts_with("GET /session/ses_test?"))
    );
    assert!(!paths.iter().any(|path| path.starts_with("POST /session?")));
    session.ensure_terminated().await.unwrap();
}

#[tokio::test]
async fn launch_rejects_a_runtime_endpoint_outside_loopback() {
    let workspace = tempfile::TempDir::new().unwrap();
    let home = tempfile::TempDir::new().unwrap();
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Docker,
        [ProcessScript::default()
            .with_endpoint("opencode-http", "192.0.2.10:4096".parse().unwrap())],
    ));
    let mut context = launch_context(workspace.path(), home.path(), None);
    context.execution = ExecutionTarget::Docker {
        image: format!("opencode-runtime@sha256:{}", "a".repeat(64)),
        uid: 1000,
        gid: 1000,
    };
    let result = OpenCodeDriver::from_config(test_config())
        .unwrap()
        .launch(backend.clone(), context)
        .await;
    let Err(error) = result else {
        panic!("a non-loopback endpoint was accepted")
    };
    assert!(error.to_string().contains("non-loopback"));
    assert_eq!(backend.specs().await[0].published_ports.len(), 1);
}

#[tokio::test]
async fn local_launch_binds_port_zero_and_trusts_only_the_listening_line() {
    let workspace = tempfile::TempDir::new().unwrap();
    let home = tempfile::TempDir::new().unwrap();
    for lines in [
        vec!["opencode server listening on http://192.0.2.10:4096"],
        vec!["opencode server listening on http://127.0.0.1:0"],
        vec!["opencode server listening on http://127.0.0.1:port"],
        vec!["starting"],
    ] {
        let backend = Arc::new(ScriptedBackend::new(
            BackendKind::Local,
            [ProcessScript::stdout_lines(lines.clone())
                .with_endpoint("opencode-http", "127.0.0.1:4096".parse().unwrap())],
        ));
        let result = OpenCodeDriver::from_config(test_config())
            .unwrap()
            .launch(
                backend.clone(),
                launch_context(workspace.path(), home.path(), None),
            )
            .await;
        assert!(result.is_err(), "{lines:?}");
        let spec = &backend.specs().await[0];
        assert!(
            spec.arguments
                .windows(2)
                .any(|pair| pair == ["--port", "0"])
        );
        assert_eq!(spec.published_ports, Vec::new());
    }
}

// The stdout line OpenCode prints once it has bound its loopback port.
fn listening(address: std::net::SocketAddr) -> ProcessScript {
    ProcessScript::stdout_lines([
        "Performing one time database migration".to_owned(),
        format!("opencode server listening on http://{address}"),
    ])
}

#[tokio::test]
async fn launch_rejects_relative_additional_directories_before_spawn() {
    let workspace = tempfile::TempDir::new().unwrap();
    let home = tempfile::TempDir::new().unwrap();
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        std::iter::empty::<ProcessScript>(),
    ));
    let mut context = launch_context(workspace.path(), home.path(), None);
    context.options.additional_directories = vec!["relative/path".to_owned()];
    let result = OpenCodeDriver::from_config(test_config())
        .unwrap()
        .launch(backend.clone(), context)
        .await;
    assert!(result.is_err());
    let specs = backend.specs().await;
    assert!(specs.is_empty(), "not empty: {specs:?}");
}

#[tokio::test]
async fn termination_cancels_a_blocked_event_read() {
    let workspace = tempfile::TempDir::new().unwrap();
    let home = tempfile::TempDir::new().unwrap();
    let fake = FakeServer::start(
        workspace.path().to_string_lossy().into_owned(),
        HOLD_SSE.to_owned(),
    )
    .await;
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [listening(fake.address)],
    ));
    let session = OpenCodeDriver::from_config(test_config())
        .unwrap()
        .launch(backend, launch_context(workspace.path(), home.path(), None))
        .await
        .unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::Ready { .. })
    ));
    let reader = tokio::spawn({
        let session = session.clone();
        async move { session.next_event().await }
    });
    tokio::task::yield_now().await;
    tokio::time::timeout(Duration::from_secs(1), session.ensure_terminated())
        .await
        .unwrap()
        .unwrap();
    assert!(reader.await.unwrap().unwrap().is_none());
}

fn test_config() -> OpenCodeConfig {
    OpenCodeConfig {
        startup_timeout: Duration::from_secs(2),
        request_timeout: Duration::from_secs(2),
        termination_grace: Duration::from_millis(100),
        ..OpenCodeConfig::new("opencode")
    }
}

#[tokio::test]
async fn kubernetes_libvirt_and_firecracker_bind_loopback_and_publish_opencode_port() {
    let image = format!(
        "registry.example.invalid/opencode@sha256:{}",
        "a".repeat(64)
    );
    let cases = [
        (
            BackendKind::Kubernetes,
            ExecutionTarget::Kubernetes {
                image: image.clone(),
                uid: 10_001,
                gid: 10_001,
            },
        ),
        (
            BackendKind::Libvirt,
            ExecutionTarget::Libvirt {
                image: Some(image.clone()),
                uid: 10_001,
                gid: 10_001,
            },
        ),
        (
            BackendKind::Firecracker,
            ExecutionTarget::Firecracker {
                image: Some(image),
                uid: 10_001,
                gid: 10_001,
            },
        ),
        (BackendKind::Bwrap, ExecutionTarget::Bwrap),
    ];

    for (kind, execution) in cases {
        let fake = FakeServer::start("/workspace".into(), HOLD_SSE.into()).await;
        let backend = Arc::new(ScriptedBackend::new(
            kind,
            [ProcessScript::stdout_lines(std::iter::empty::<&str>())
                .with_endpoint("opencode-http", fake.address)],
        ));
        let mut context = launch_context(
            std::path::Path::new("/workspace"),
            std::path::Path::new("/home/agent"),
            None,
        );
        context.execution = execution;
        let driver = OpenCodeDriver::from_config(test_config()).unwrap();
        let session = driver.launch(backend.clone(), context).await.unwrap();
        let specs = backend.specs().await;
        assert_eq!(specs.len(), 1);
        assert!(
            specs[0]
                .arguments
                .windows(2)
                .any(|pair| pair == ["--hostname", "127.0.0.1"]),
            "{kind:?} must bind guest OpenCode to 127.0.0.1"
        );
        assert_eq!(specs[0].published_ports.len(), 1);
        assert_eq!(specs[0].published_ports[0].name, "opencode-http");
        assert_eq!(
            specs[0].published_ports[0].container_port,
            test_config().container_port
        );
        assert!(matches!(
            session.next_event().await.unwrap(),
            Some(HarnessEvent::Ready { .. })
        ));
        session.ensure_terminated().await.unwrap();
    }
}

fn launch_context(
    workspace: &std::path::Path,
    home: &std::path::Path,
    resume_provider_session_id: Option<ProviderSessionId>,
) -> DriverLaunchContext {
    DriverLaunchContext {
        session_id: SessionId::new(),
        harness: HarnessKind::OpenCode,
        workspace: workspace.to_path_buf(),
        home: home.to_path_buf(),
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        options: HarnessOptions {
            model: Some("openai/gpt-5".to_owned()),
            ..HarnessOptions::default()
        },
        resume_provider_session_id,
        mcp_bridge: None,
        staged_workspace: None,
        external_mcp_servers: Vec::new(),
    }
}

async fn assert_launch_is_private(backend: &ScriptedBackend) {
    let specs = backend.specs().await;
    let spec = &specs[0];
    assert!(
        spec.arguments
            .windows(2)
            .any(|pair| pair == ["--hostname", "127.0.0.1"])
    );
    assert!(
        spec.arguments
            .iter()
            .any(|argument| argument == "--mdns=false")
    );
    let password = spec
        .environment
        .iter()
        .find_map(|(name, value)| (name == "OPENCODE_SERVER_PASSWORD").then_some(value))
        .unwrap();
    assert!(matches!(password, EnvironmentValue::Secret(_)));
    assert!(password.expose().len() >= 40);
    let debug = format!("{spec:?}");
    assert!(!debug.contains(password.expose()));
    assert!(debug.contains("REDACTED"));
    let permission_config = spec
        .environment
        .iter()
        .find_map(|(name, value)| (name == "OPENCODE_CONFIG_CONTENT").then_some(value.expose()))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(permission_config).unwrap(),
        json!({"mcp": {}, "permission": "ask"})
    );
}

async fn assert_requests(fake: &FakeServer) {
    assert!(fake.auth_is_valid.load(Ordering::SeqCst));
    let requests = fake.requests.lock().await;
    let prompt = requests
        .iter()
        .find(|request| request.path.starts_with("/session/ses_test/prompt_async?"))
        .unwrap();
    let prompt: Value = serde_json::from_slice(&prompt.body).unwrap();
    assert_eq!(prompt["parts"][0]["text"], "build it");
    assert_eq!(prompt["model"]["providerID"], "openai");
    let approval = requests
        .iter()
        .find(|request| request.path.starts_with("/permission/per_test/reply?"))
        .unwrap();
    let approval: Value = serde_json::from_slice(&approval.body).unwrap();
    assert_eq!(approval["reply"], "always");
    assert!(
        requests
            .iter()
            .any(|request| request.path.starts_with("/session/ses_test/abort?"))
    );
}

fn event_stream() -> String {
    [
        provider_event(
            "session.status",
            &json!({
                "sessionID": "ses_test", "status": { "type": "busy" }
            }),
        ),
        part_event(json!({ "id": "prt_text", "type": "text" })),
        provider_event(
            "message.part.delta",
            &json!({
                "sessionID": "ses_test", "messageID": "msg_test", "partID": "prt_text",
                "field": "text", "delta": "hello"
            }),
        ),
        part_event(json!({ "id": "prt_reason", "type": "reasoning" })),
        provider_event(
            "message.part.delta",
            &json!({
                "sessionID": "ses_test", "messageID": "msg_test", "partID": "prt_reason",
                "field": "text", "delta": "thinking"
            }),
        ),
        part_event(json!({
            "id": "prt_tool", "type": "tool", "callID": "call_test", "tool": "bash",
            "state": { "status": "running", "input": {}, "time": { "start": 1 }, "title": "Run" }
        })),
        part_event(json!({
            "id": "prt_tool", "type": "tool", "callID": "call_test", "tool": "bash",
            "state": { "status": "completed", "input": {}, "output": "done", "title": "Run",
                "metadata": {}, "time": { "start": 1, "end": 2 } }
        })),
        part_event(json!({
            "id": "prt_finish", "type": "step-finish", "reason": "stop", "cost": 0,
            "tokens": { "input": 11, "output": 7, "reasoning": 23,
                "cache": { "read": 0, "write": 0 } }
        })),
        provider_event(
            "permission.v2.asked",
            &json!({
                "id": "per_test", "sessionID": "ses_test", "action": "bash",
                "resources": ["cargo test"], "metadata": {}
            }),
        ),
        provider_event("session.idle", &json!({ "sessionID": "ses_test" })),
    ]
    .concat()
}

fn part_event(mut part: Value) -> String {
    let object = part.as_object_mut().unwrap();
    object.insert("sessionID".to_owned(), json!("ses_test"));
    object.insert("messageID".to_owned(), json!("msg_test"));
    provider_event(
        "message.part.updated",
        &json!({ "sessionID": "ses_test", "part": part, "time": 1 }),
    )
}

fn provider_event(event_type: &str, properties: &Value) -> String {
    format!(
        "data: {}\n\n",
        serde_json::to_string(&json!({ "type": event_type, "properties": properties })).unwrap()
    )
}

struct FakeServer {
    address: std::net::SocketAddr,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    auth_is_valid: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

struct CapturedRequest {
    method: String,
    path: String,
    body: Vec<u8>,
}

impl FakeServer {
    async fn start(directory: String, sse: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let auth_is_valid = Arc::new(AtomicBool::new(true));
        let task = tokio::spawn(serve(
            listener,
            directory,
            sse,
            requests.clone(),
            auth_is_valid.clone(),
        ));
        Self {
            address,
            requests,
            auth_is_valid,
            task,
        }
    }

    async fn paths(&self) -> Vec<String> {
        self.requests
            .lock()
            .await
            .iter()
            .map(|request| format!("{} {}", request.method, request.path))
            .collect()
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(
    listener: TcpListener,
    directory: String,
    sse: String,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    auth_is_valid: Arc<AtomicBool>,
) {
    while let Ok((stream, _)) = listener.accept().await {
        let directory = directory.clone();
        let sse = sse.clone();
        let requests = requests.clone();
        let auth_is_valid = auth_is_valid.clone();
        tokio::spawn(async move {
            let _ = handle(stream, &directory, &sse, requests, auth_is_valid).await;
        });
    }
}

async fn handle(
    mut stream: TcpStream,
    directory: &str,
    sse: &str,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    auth_is_valid: Arc<AtomicBool>,
) -> std::io::Result<()> {
    let (head, body) = read_request(&mut stream).await?;
    let mut lines = head.lines();
    let first = lines.next().unwrap_or_default();
    let mut first = first.split_whitespace();
    let method = first.next().unwrap_or_default().to_owned();
    let path = first.next().unwrap_or_default().to_owned();
    let authorization = lines.find_map(|line| {
        line.split_once(':').and_then(|(name, value)| {
            name.eq_ignore_ascii_case("authorization")
                .then(|| value.trim().to_owned())
        })
    });
    if !authorization.as_deref().is_some_and(valid_basic_auth) {
        auth_is_valid.store(false, Ordering::SeqCst);
        return write_response(&mut stream, 401, "application/json", b"{}").await;
    }
    requests.lock().await.push(CapturedRequest {
        method: method.clone(),
        path: path.clone(),
        body,
    });
    let route = path.split('?').next().unwrap_or_default();
    match (method.as_str(), route) {
        ("GET", "/agent") if sse != HOLD_SSE => write_response(&mut stream,200,"application/json", br#"[{"name":"plan","mode":"primary"}]"#).await,
        ("GET", "/global/health") => {
            write_json(
                &mut stream,
                200,
                &json!({ "healthy": true, "version": "1.17.7" }),
            )
            .await
        }
        ("GET", "/provider") if sse != HOLD_SSE => {
            write_json(
                &mut stream,
                200,
                &json!({
                    "connected":["test", "custom"], "default":{"test":"small"}, "all":[
                        {"id":"test","models":{"small":if sse=="__controls__"{json!({"variants":{"low":{},"high":{}}})}else{json!({})},"large":{}}},
                        {"id":"custom","models":{"local":{}}},
                        {"id":"unconfigured","models":{"paid":{}}}
                    ]
                }),
            )
            .await
        }
        ("GET", "/doc") => {let mut schema=openapi();if sse=="__controls__"{schema["paths"]["/session/{sessionID}"]["patch"]=json!({"requestBody":{"content":{"application/json":{"schema":{"properties":{"permission":{"type":"array"}}}}}}});}write_json(&mut stream,200,&schema).await},
        ("PATCH", "/session/ses_test") => {let mut response=session_json(directory);response["permission"]=json!([{"permission":"*","pattern":"*","action":"allow"}]);write_json(&mut stream,200,&response).await},
        ("POST", "/session") | ("GET", "/session/ses_test") => {
            write_json(&mut stream, 200, &session_json(directory)).await
        }
        ("GET", "/session/status") => {
            write_json(&mut stream, 200, &json!({ "ses_test": { "type": "idle" } })).await
        }
        ("GET", "/event") => {
            if sse == HOLD_SSE {
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: keep-alive\r\n\r\n",
                    )
                    .await?;
                stream.flush().await?;
                std::future::pending().await
            } else {
                write_response(&mut stream, 200, "text/event-stream", sse.as_bytes()).await
            }
        }
        ("POST", "/session/ses_test/prompt_async") => {
            write_response(&mut stream, 204, "application/json", b"").await
        }
        ("POST", "/session/ses_test/abort") => {
            write_response(&mut stream, 200, "application/json", b"false").await
        }
        ("POST", "/permission/per_test/reply" | "/question/que_test/reply") => {
            write_response(&mut stream, 200, "application/json", b"true").await
        }
        _ => write_response(&mut stream, 404, "application/json", b"{}").await,
    }
}

async fn read_request(stream: &mut TcpStream) -> std::io::Result<(String, Vec<u8>)> {
    let mut bytes = Vec::new();
    let header_end = loop {
        let mut buffer = [0_u8; 4_096];
        let count = stream.read(&mut buffer).await?;
        if count == 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
        }
        bytes.extend_from_slice(&buffer[..count]);
        if bytes.len() > 2_097_152 {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
        }
        if let Some(index) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break index + 4;
        }
    };
    let head = String::from_utf8(bytes[..header_end].to_vec())
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidData))?;
    let length = head
        .lines()
        .find_map(|line| {
            line.split_once(':').and_then(|(name, value)| {
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
        })
        .unwrap_or(0);
    while bytes.len() < header_end + length {
        let mut buffer = [0_u8; 4_096];
        let count = stream.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
    Ok((head, bytes[header_end..header_end + length].to_vec()))
}

fn valid_basic_auth(value: &str) -> bool {
    let Some(encoded) = value.strip_prefix("Basic ") else {
        return false;
    };
    let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
        return false;
    };
    decoded.starts_with(b"gatehouse:") && decoded.len() >= "gatehouse:".len() + 40
}

async fn write_json(stream: &mut TcpStream, status: u16, value: &Value) -> std::io::Result<()> {
    let body = serde_json::to_vec(value).unwrap();
    write_response(stream, status, "application/json", &body).await
}

async fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        401 => "Unauthorized",
        _ => "Not Found",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.shutdown().await
}

fn session_json(directory: &str) -> Value {
    json!({
        "id": "ses_test", "directory": directory, "title": "test", "version": "1.17.7",
        "slug": "test", "projectID": "global", "time": { "created": 1, "updated": 1 }
    })
}

fn openapi() -> Value {
    let mut paths = serde_json::Map::new();
    for (path, method) in [
        ("/global/health", "get"),
        ("/event", "get"),
        ("/session", "post"),
        ("/session/{sessionID}", "get"),
        ("/session/status", "get"),
        ("/session/{sessionID}/prompt_async", "post"),
        ("/session/{sessionID}/abort", "post"),
        ("/permission/{requestID}/reply", "post"),
        ("/question/{requestID}/reply", "post"),
    ] {
        paths.insert(path.to_owned(), json!({ (method): {} }));
    }
    json!({ "openapi": "3.1.0", "paths": paths })
}

#[tokio::test]
async fn image_prompt_preserves_the_confirmed_next_turn_model() {
    let workspace = tempfile::TempDir::new().unwrap();
    let home = tempfile::TempDir::new().unwrap();
    let fake = FakeServer::start(
        workspace.path().to_string_lossy().into_owned(),
        HOLD_SSE.into(),
    )
    .await;
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [listening(fake.address)],
    ));
    let session = OpenCodeDriver::from_config(test_config())
        .unwrap()
        .launch(backend, launch_context(workspace.path(), home.path(), None))
        .await
        .unwrap();
    session.next_event().await.unwrap();
    session
        .send(HarnessCommand::SelectModel {
            model: "test/next".into(),
        })
        .await
        .unwrap();
    let reader = tokio::spawn({
        let session = session.clone();
        async move { session.next_event().await }
    });
    session
        .send(HarnessCommand::SendRichMessage {
            turn_id: TurnId::new(),
            text: String::new(),
            images: vec![gatehouse_wire::ImageAttachment {
                image_id: gatehouse_wire::RequestId::new(),
                media_type: "image/png".into(),
                data_base64: "aW1hZ2U=".into(),
            }],
        })
        .await
        .unwrap();
    let event = tokio::time::timeout(Duration::from_secs(2), reader)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        event,
        Some(HarnessEvent::ModelChanged {
            model: "test/next".into()
        })
    );
    let requests = fake.requests.lock().await;
    let prompt = requests
        .iter()
        .find(|r| r.path.starts_with("/session/ses_test/prompt_async?"))
        .unwrap();
    let body: Value = serde_json::from_slice(&prompt.body).unwrap();
    assert_eq!(
        body["model"],
        json!({"providerID":"test", "modelID":"next"})
    );
    assert_eq!(
        body["parts"][0],
        json!({"type":"file","mime":"image/png","url":"data:image/png;base64,aW1hZ2U="})
    );
    drop(requests);
    session.ensure_terminated().await.unwrap();
}

#[tokio::test]
async fn model_catalog_uses_connected_providers_and_discovery_failure_preserves_session() {
    for stream in [event_stream(), HOLD_SSE.to_owned()] {
        let workspace = tempfile::TempDir::new().unwrap();
        let home = tempfile::TempDir::new().unwrap();
        let is_unavailable = stream == HOLD_SSE;
        let fake = FakeServer::start(workspace.path().to_string_lossy().into_owned(), stream).await;
        let backend = Arc::new(ScriptedBackend::new(
            BackendKind::Local,
            [listening(fake.address)],
        ));
        let mut context = launch_context(workspace.path(), home.path(), None);
        context.options.model = Some("test/current".into());
        let session = OpenCodeDriver::from_config(test_config())
            .unwrap()
            .launch(backend, context)
            .await
            .unwrap();
        let Some(HarnessEvent::Ready { capabilities, .. }) = session.next_event().await.unwrap()
        else {
            panic!("session did not become ready")
        };
        if is_unavailable {
            assert_eq!(capabilities.models, ["test/current"]);
        } else {
            assert_eq!(
                capabilities.models,
                ["custom/local", "test/large", "test/small", "test/current"]
            );
        }
        assert!(fake.auth_is_valid.load(Ordering::SeqCst));
        session.ensure_terminated().await.unwrap();
    }
}

#[tokio::test]
async fn selected_provider_default_never_falls_back_to_another_connected_account() {
    for (selected, expected) in [
        ("test", Some("small")),
        ("custom", Some("local")),
        ("unconfigured", None),
    ] {
        let workspace = tempfile::TempDir::new().unwrap();
        let home = tempfile::TempDir::new().unwrap();
        let fake = FakeServer::start(
            workspace.path().to_string_lossy().into_owned(),
            event_stream(),
        )
        .await;
        let backend = Arc::new(ScriptedBackend::new(
            BackendKind::Local,
            [listening(fake.address)],
        ));
        let mut context = launch_context(workspace.path(), home.path(), None);
        context.options.model = None;
        context.options.provider_id = Some(selected.into());
        let result = OpenCodeDriver::from_config(test_config())
            .unwrap()
            .launch(backend, context)
            .await;
        let Some(expected_model) = expected else {
            assert!(result.is_err());
            continue;
        };
        let session = result.unwrap();
        let Some(HarnessEvent::Ready { capabilities, .. }) = session.next_event().await.unwrap()
        else {
            panic!("session did not become ready")
        };
        assert!(
            capabilities
                .models
                .iter()
                .all(|model| model.starts_with(&format!("{selected}/")))
        );
        session
            .send(HarnessCommand::SendMessage {
                turn_id: TurnId::new(),
                text: "hello".into(),
            })
            .await
            .unwrap();
        assert!(
            matches!(session.next_event().await.unwrap(), Some(HarnessEvent::ModelChanged { model }) if model == format!("{selected}/{expected_model}"))
        );
        let requests = fake.requests.lock().await;
        let request = requests
            .iter()
            .find(|request| request.path.starts_with("/session/ses_test/prompt_async"))
            .unwrap();
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["model"]["providerID"], selected);
        assert_eq!(body["model"]["modelID"], expected_model);
        drop(requests);
        session.ensure_terminated().await.unwrap();
    }
}

#[tokio::test]
async fn selected_provider_without_explicit_model_fails_when_discovery_is_unavailable() {
    let workspace = tempfile::TempDir::new().unwrap();
    let home = tempfile::TempDir::new().unwrap();
    let fake = FakeServer::start(
        workspace.path().to_string_lossy().into_owned(),
        HOLD_SSE.into(),
    )
    .await;
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [listening(fake.address)],
    ));
    let mut context = launch_context(workspace.path(), home.path(), None);
    context.options.model = None;
    context.options.provider_id = Some("test".into());
    assert!(
        OpenCodeDriver::from_config(test_config())
            .unwrap()
            .launch(backend, context)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn custom_endpoint_configuration_survives_permission_policy_setup() {
    for protocol in [
        gatehouse_wire::ProviderProtocol::AnthropicMessages,
        gatehouse_wire::ProviderProtocol::OpenAiResponses,
        gatehouse_wire::ProviderProtocol::OpenAiChatCompletions,
    ] {
        ensure_custom_endpoint_configuration(protocol).await;
    }
}

async fn ensure_custom_endpoint_configuration(protocol: gatehouse_wire::ProviderProtocol) {
    let workspace = tempfile::TempDir::new().unwrap();
    let home = tempfile::TempDir::new().unwrap();
    let fake = FakeServer::start(
        workspace.path().to_string_lossy().into_owned(),
        HOLD_SSE.into(),
    )
    .await;
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [listening(fake.address)],
    ));
    let mut context = launch_context(workspace.path(), home.path(), None);
    context.options.provider_id = Some("gatehouse".into());
    context.options.model = Some("gatehouse/openai/manual-model".into());
    context.options.provider_endpoint = Some(gatehouse_wire::ProviderEndpoint {
        protocol: Some(protocol),
        url: "https://models.example.test/v1".into(),
        models: vec!["custom-small".into()],
    });
    context.options.approval_policy = gatehouse_wire::ApprovalPolicy::Never;
    let session = OpenCodeDriver::from_config(test_config())
        .unwrap()
        .launch(backend.clone(), context)
        .await
        .unwrap();
    let specs = backend.specs().await;
    let config = specs[0]
        .environment
        .iter()
        .find_map(|(name, value)| (name == "OPENCODE_CONFIG_CONTENT").then_some(value.expose()))
        .unwrap();
    let config: Value = serde_json::from_str(config).unwrap();
    assert!(specs[0].environment.iter().any(|(name, value)| {
        name == "OPENCODE_DISABLE_MODELS_FETCH" && value.expose() == "true"
    }));
    assert!(
        !fake
            .requests
            .lock()
            .await
            .iter()
            .any(|request| { request.path.split('?').next() == Some("/provider") })
    );
    assert_eq!(config["permission"], "deny");
    assert_eq!(
        config["provider"]["gatehouse"]["options"]["baseURL"],
        "https://models.example.test/v1"
    );
    assert!(
        config["provider"]["gatehouse"]["models"]
            .get("custom-small")
            .is_some()
    );
    assert!(config["provider"]["gatehouse"]["models"]["openai/manual-model"].is_object());
    assert!(
        matches!(session.next_event().await.unwrap(), Some(HarnessEvent::Ready { capabilities, .. }) if capabilities.models.contains(&"gatehouse/openai/manual-model".into()))
    );
    assert!(
        session
            .send(HarnessCommand::SelectModel {
                model: "gatehouse/unregistered".into()
            })
            .await
            .is_err()
    );
    assert!(
        matches!(session.next_event().await.unwrap(), Some(HarnessEvent::Error { code, .. }) if code == "model_rejected")
    );
    session
        .send(HarnessCommand::SelectModel {
            model: "gatehouse/custom-small".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ModelChanged {
            model: "gatehouse/custom-small".into()
        })
    );
    session.ensure_terminated().await.unwrap();
}

#[tokio::test]
async fn configured_gateway_uses_first_model_without_provider_discovery() {
    let workspace = tempfile::TempDir::new().unwrap();
    let home = tempfile::TempDir::new().unwrap();
    let fake = FakeServer::start(
        workspace.path().to_string_lossy().into_owned(),
        HOLD_SSE.into(),
    )
    .await;
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [listening(fake.address)],
    ));
    let mut context = launch_context(workspace.path(), home.path(), None);
    context.options.model = None;
    context.options.provider_id = Some("gatehouse".into());
    context.options.provider_endpoint = Some(gatehouse_wire::ProviderEndpoint {
        protocol: Some(gatehouse_wire::ProviderProtocol::OpenAiChatCompletions),
        url: "https://models.example.test/v1".into(),
        models: vec!["openai/custom-small".into(), "custom-large".into()],
    });
    let session = OpenCodeDriver::from_config(test_config())
        .unwrap()
        .launch(backend, context)
        .await
        .unwrap();
    assert!(matches!(session.next_event().await.unwrap(),
        Some(HarnessEvent::Ready { capabilities, .. })
        if capabilities.models == ["gatehouse/openai/custom-small", "gatehouse/custom-large"]));
    session
        .send(HarnessCommand::SendMessage {
            turn_id: TurnId::new(),
            text: "Test".into(),
        })
        .await
        .unwrap();
    let requests = fake.requests.lock().await;
    assert!(
        !requests
            .iter()
            .any(|request| request.path.starts_with("/provider"))
    );
    let prompt = requests
        .iter()
        .find(|request| request.path.contains("prompt_async"))
        .unwrap();
    let body: Value = serde_json::from_slice(&prompt.body).unwrap();
    assert_eq!(
        body["model"],
        json!({"providerID":"gatehouse", "modelID":"openai/custom-small"})
    );
    drop(requests);
    session.ensure_terminated().await.unwrap();
}

#[tokio::test]
async fn startup_timeout_identifies_health_readiness() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http = crate::http::OpenCodeHttp::new(
        listener.local_addr().unwrap(),
        crate::auth::BasicCredentials::generate().unwrap(),
        Duration::from_secs(2),
    )
    .unwrap();
    let error = http
        .await_ready(Duration::from_millis(30))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("health readiness timed out"));
}

#[test]
fn wire_schema_errors_do_not_echo_response_values() {
    let error = orch_opencode_wire::HealthResponse::decode(
        br#"{"healthy":"private-token-material","version":"1.18.10"}"#,
    )
    .unwrap_err();
    let safe = crate::error::wire(error).to_string();
    assert!(safe.contains("expected JSON schema"));
    assert!(!safe.contains("private-token-material"));
}

#[tokio::test]
async fn session_controls_use_advertised_variants_and_authorized_permission_patch() {
    let workspace = tempfile::TempDir::new().unwrap();
    let home = tempfile::TempDir::new().unwrap();
    let fake = FakeServer::start(
        workspace.path().to_string_lossy().into_owned(),
        "__controls__".into(),
    )
    .await;
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [listening(fake.address)],
    ));
    let mut context = launch_context(workspace.path(), home.path(), None);
    context.options.model = Some("test/small".into());
    context
        .options
        .allowed_approval_policies
        .insert(gatehouse_wire::ApprovalPolicy::FullAccess);
    let session = OpenCodeDriver::from_config(test_config())
        .unwrap()
        .launch(backend, context)
        .await
        .unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::Ready { .. })
    ));
    assert!(
        matches!(session.next_event().await.unwrap(),Some(HarnessEvent::ControlsAvailable{model_efforts,..}) if model_efforts["test/small"].contains(&gatehouse_wire::Effort::High))
    );
    assert!(
        session
            .send(HarnessCommand::SetApprovalPolicy {
                policy: gatehouse_wire::ApprovalPolicy::Never
            })
            .await
            .is_err()
    );
    session
        .send(HarnessCommand::SelectEffort {
            effort: Some(gatehouse_wire::Effort::High),
        })
        .await
        .unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::EffortChanged {
            effort: Some(gatehouse_wire::Effort::High)
        })
    ));
    assert!(
        session
            .send(HarnessCommand::SelectModel {
                model: "test/large".into()
            })
            .await
            .is_err()
    );
    session
        .send(HarnessCommand::SetApprovalPolicy {
            policy: gatehouse_wire::ApprovalPolicy::FullAccess,
        })
        .await
        .unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ApprovalPolicyChanged {
            policy: gatehouse_wire::ApprovalPolicy::FullAccess
        })
    ));
    session
        .send(HarnessCommand::SetPlanMode { enabled: true })
        .await
        .unwrap();
    assert_eq!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::PlanModeChanged { enabled: true })
    );
    session
        .send(HarnessCommand::SendMessage {
            turn_id: TurnId::new(),
            text: "Test effort".into(),
        })
        .await
        .unwrap();
    let requests = fake.requests.lock().await;
    assert_plan_request(&requests);
}

fn assert_plan_request(requests: &[CapturedRequest]) {
    let patch = requests
        .iter()
        .find(|request| request.method == "PATCH")
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&patch.body).unwrap()["permission"],
        json!([{"permission":"*","pattern":"*","action":"allow"}])
    );
    let prompt = requests
        .iter()
        .find(|request| request.path.starts_with("/session/ses_test/prompt_async"))
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&prompt.body).unwrap()["agent"],
        "plan"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&prompt.body).unwrap()["variant"],
        "high"
    );
}

#[test]
fn opencode_mcp_config_is_single_line_and_locked_down_when_disabled() {
    let dir = tempfile::TempDir::new().unwrap();
    let creds = crate::auth::BasicCredentials::generate().unwrap();
    let mut ctx = launch_context(dir.path(), dir.path(), None);
    let disabled =
        crate::driver::launch::build(BackendKind::Local, &ctx, &OpenCodeConfig::default(), &creds)
            .unwrap();
    let cfg_off = disabled
        .spec
        .environment
        .iter()
        .find_map(|(k, v)| (k == "OPENCODE_CONFIG_CONTENT").then_some(v.expose()))
        .unwrap();
    assert!(!cfg_off.contains('\n') && !cfg_off.contains('\r'));
    let parsed_off: Value = serde_json::from_str(cfg_off).unwrap();
    assert_eq!(parsed_off["mcp"], json!({}));

    ctx.mcp_bridge = Some(orch_driver::McpBridgeInjection {
        transport: orch_driver::McpBridgeTransport::Stdio {
            command: "gatehouse".into(),
            args: vec!["mcp-bridge".into()],
        },
        env_vars: vec![(
            "MOCHIBA_MCP_TOKEN".into(),
            orch_runtime::EnvironmentValue::Secret(orch_runtime::SecretString::new("a".repeat(64))),
        )],
        mcp_ca_pem: None,
        http_bearer_secret: None,
    });
    let enabled =
        crate::driver::launch::build(BackendKind::Local, &ctx, &OpenCodeConfig::default(), &creds)
            .unwrap();
    let cfg_on = enabled
        .spec
        .environment
        .iter()
        .find_map(|(k, v)| (k == "OPENCODE_CONFIG_CONTENT").then_some(v.expose()))
        .unwrap();
    assert!(!cfg_on.contains('\n') && !cfg_on.contains('\r'));
    let parsed_on: Value = serde_json::from_str(cfg_on).unwrap();
    assert_eq!(parsed_on["mcp"]["mochiba"]["type"], "local");
    assert_eq!(parsed_on["mcp"]["mochiba"]["enabled"], true);
}

#[test]
fn opencode_injects_external_mcp_servers_with_timeout_ms() {
    let dir = tempfile::TempDir::new().unwrap();
    let creds = crate::auth::BasicCredentials::generate().unwrap();
    let mut ctx = launch_context(dir.path(), dir.path(), None);
    ctx.external_mcp_servers
        .push(orch_driver::ExternalMcpInjection {
            id: "linear-mcp".into(),
            transport: orch_driver::McpBridgeTransport::Stdio {
                command: "/usr/local/bin/gatehouse".into(),
                args: vec![
                    "mcp-bridge".into(),
                    "--raw-proxy".into(),
                    "--upstream-env".into(),
                    "MOCHIBA_EXT_MCP_UPSTREAM_0".into(),
                    "--token-env".into(),
                    "MOCHIBA_EXT_MCP_TOKEN_0".into(),
                ],
            },
            env_vars: vec![(
                "MOCHIBA_EXT_MCP_TOKEN_0".into(),
                orch_runtime::EnvironmentValue::Secret(orch_runtime::SecretString::new("tok")),
            )],
            timeout_seconds: 60,
        });
    let built =
        crate::driver::launch::build(BackendKind::Local, &ctx, &OpenCodeConfig::default(), &creds)
            .unwrap();
    let cfg = built
        .spec
        .environment
        .iter()
        .find_map(|(k, v)| (k == "OPENCODE_CONFIG_CONTENT").then_some(v.expose()))
        .unwrap();
    let parsed: Value = serde_json::from_str(cfg).unwrap();
    assert_eq!(parsed["mcp"]["linear-mcp"]["type"], "local");
    assert_eq!(parsed["mcp"]["linear-mcp"]["enabled"], true);
    assert_eq!(parsed["mcp"]["linear-mcp"]["timeout"], 60_000);
}
