use gatehouse_wire::*;
use mochiba_gateway::MachineStream;
use mochiba_session_events::SessionIngest;
use mochiba_state::{Gatehouse, Machine, SessionRecord};
use orch_control::FilesystemOutcome;
use std::collections::BTreeMap;
use tokio::sync::Mutex;

pub(crate) async fn event(
    server: &Gatehouse,
    connection: RequestId,
    session: SessionId,
    event: HarnessEvent,
) {
    let (_, machine): (_, Machine) = server.document("machines", "switch-machine").await.unwrap();
    let (_, record): (_, SessionRecord) = server
        .document("sessions", &session.to_string())
        .await
        .unwrap();
    server
        .ingest(
            "switch-machine",
            connection,
            machine.received_events + 1,
            EventEnvelope {
                session_id: session,
                sequence: record.last_sequence + 1,
                emitted_at_unix_ms: mochiba_state::now() * 1000,
                event,
            },
        )
        .await
        .unwrap();
}

pub(super) async fn filesystem(
    storage: &Mutex<BTreeMap<String, Vec<u8>>>,
    request: &FilesystemRequest,
) -> FilesystemOutcome {
    let mut files = storage.lock().await;
    match request.operation.clone() {
        FilesystemOperation::Create { bytes } if !files.contains_key(&request.path) => {
            let size = bytes.len() as u64;
            files.insert(request.path.clone(), bytes);
            FilesystemOutcome::Success {
                response: FilesystemResponse::Created {
                    entry: FilesystemEntry {
                        name: request.path.clone(),
                        is_directory: false,
                        size,
                        version: "v1".into(),
                    },
                },
            }
        }
        FilesystemOperation::Create { .. } => FilesystemOutcome::Failed {
            reason: orch_control::FilesystemFailure::Conflict,
        },
        FilesystemOperation::Read { .. } => FilesystemOutcome::Success {
            response: FilesystemResponse::Read {
                bytes: files[&request.path].clone(),
                version: "v1".into(),
                is_eof: true,
            },
        },
        _ => panic!("unexpected filesystem operation"),
    }
}

pub(super) async fn start(
    server: &Gatehouse,
    connection: RequestId,
    sequence: u64,
    envelope: &StartSessionEnvelope,
    workspace_from: Option<SessionId>,
    fail_harness: Option<HarnessKind>,
    suspended: &Mutex<BTreeMap<SessionId, bool>>,
) {
    if let Some(parent) = workspace_from {
        assert_eq!(suspended.lock().await.get(&parent), Some(&true));
    }
    if workspace_from.is_some() {
        assert!(!suspended.lock().await.values().any(|value| !value));
    }
    let is_success = fail_harness != Some(envelope.request.harness);
    server
        .assignment_result("switch-machine", connection, sequence, is_success, None)
        .await
        .unwrap();
    if is_success {
        suspended
            .lock()
            .await
            .insert(envelope.request.session_id, false);
        event(
            server,
            connection,
            envelope.request.session_id,
            HarnessEvent::Ready {
                provider_session_id: ProviderSessionId::parse(format!(
                    "native-{}",
                    envelope.request.session_id
                ))
                .unwrap(),
                capabilities: HarnessCapabilities {
                    planning_method: None,
                    is_resume_supported: true,
                    is_steering_supported: false,
                    is_resize_supported: false,
                    models: vec!["test-model".into()],
                },
            },
        )
        .await;
    }
}

pub(super) async fn command(
    server: &Gatehouse,
    connection: RequestId,
    sequence: u64,
    envelope: CommandEnvelope,
    suspended: &Mutex<BTreeMap<SessionId, bool>>,
) {
    assert_eq!(
        suspended.lock().await.get(&envelope.session_id),
        Some(&false)
    );
    server
        .assignment_result("switch-machine", connection, sequence, true, None)
        .await
        .unwrap();
    if let HarnessCommand::SendMessage { turn_id, text } = envelope.command {
        assert!(!text.is_empty(), "message text is empty");
        event(
            server,
            connection,
            envelope.session_id,
            HarnessEvent::TextDelta {
                turn_id,
                text: "Mock answer".into(),
            },
        )
        .await;
        event(
            server,
            connection,
            envelope.session_id,
            HarnessEvent::TurnCompleted {
                turn_id,
                is_success: true,
                summary: None,
            },
        )
        .await;
    }
}
