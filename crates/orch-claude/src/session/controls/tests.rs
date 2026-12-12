use super::*;
use orch_runtime::{BackendKind, ExecutionBackend, LaunchSpec};
use orch_testkit::{ProcessScript, ScriptedBackend};
use serde_json::{Value, json};

#[tokio::test]
async fn settings_are_bounded_by_grants_and_only_acknowledged_changes_become_active() {
    let (backend, id, session) = session().await;
    let options = gatehouse_wire::HarnessOptions {
        model: Some("sonnet".into()),
        allowed_approval_policies: [ApprovalPolicy::Auto, ApprovalPolicy::FullAccess].into(),
        ..Default::default()
    };
    session.configure_controls(&options).await;
    session
        .controls
        .lock()
        .await
        .efforts
        .insert("sonnet".into(), vec![Effort::Low, Effort::High]);
    assert!(
        session
            .set_controls(HarnessCommand::SetApprovalPolicy {
                policy: ApprovalPolicy::Auto
            })
            .await
            .is_err()
    );
    assert!(
        session
            .set_controls(HarnessCommand::SetApprovalPolicy {
                policy: ApprovalPolicy::Never
            })
            .await
            .is_err()
    );
    assert!(
        session
            .set_controls(HarnessCommand::SelectEffort {
                effort: Some(Effort::Max)
            })
            .await
            .is_err()
    );
    session
        .set_controls(HarnessCommand::SelectEffort {
            effort: Some(Effort::High),
        })
        .await
        .unwrap();
    let writes = backend.writes(&id).await.unwrap();
    let request: Value = serde_json::from_slice(writes.last().unwrap()).unwrap();
    assert_eq!(
        request["request"],
        json!({"subtype":"apply_flag_settings","settings":{"effortLevel":"high"}})
    );
    assert_eq!(session.controls.lock().await.effort, None);
    let output=ClaudeOutput::decode(&serde_json::to_vec(&json!({"type":"control_response","response":{"subtype":"success","request_id":request["request_id"],"response":{}}})).unwrap(),4096).unwrap();
    assert_eq!(
        session.controls_response(&output).await,
        Some(HarnessEvent::EffortChanged {
            effort: Some(Effort::High)
        })
    );
    assert!(
        !session
            .controls
            .lock()
            .await
            .is_model_allowed("unknown-model")
    );
    session
        .set_controls(HarnessCommand::SetApprovalPolicy {
            policy: ApprovalPolicy::FullAccess,
        })
        .await
        .unwrap();
    let writes = backend.writes(&id).await.unwrap();
    let request: Value = serde_json::from_slice(writes.last().unwrap()).unwrap();
    assert_eq!(
        request["request"],
        json!({"subtype":"set_permission_mode","mode":"bypassPermissions"})
    );
    let rejected=ClaudeOutput::decode(&serde_json::to_vec(&json!({"type":"control_response","response":{"subtype":"error","request_id":request["request_id"],"error":"private provider details"}})).unwrap(),4096).unwrap();
    assert!(
        matches!(session.controls_response(&rejected).await,Some(HarnessEvent::Error{code,message,..}) if code=="controls_rejected" && !message.contains("private"))
    );
}

#[tokio::test]
async fn plan_mode_acknowledgement_preserves_the_granted_permissions() {
    let (backend, id, session) = session().await;
    session
        .configure_controls(&gatehouse_wire::HarnessOptions::default())
        .await;
    for (enabled, native_mode) in [(true, "plan"), (false, "default")] {
        session
            .set_controls(HarnessCommand::SetPlanMode { enabled })
            .await
            .unwrap();
        assert!(session.controls.lock().await.is_plan_pending());
        let writes = backend.writes(&id).await.unwrap();
        let request: Value = serde_json::from_slice(writes.last().unwrap()).unwrap();
        assert_eq!(
            request["request"],
            json!({"subtype":"set_permission_mode","mode":native_mode})
        );
        let ack = ClaudeOutput::decode(&serde_json::to_vec(&json!({"type":"control_response","response":{"subtype":"success","request_id":request["request_id"],"response":{}}})).unwrap(),4096).unwrap();
        assert_eq!(
            session.controls_response(&ack).await,
            Some(HarnessEvent::PlanModeChanged { enabled })
        );
        if enabled {
            assert!(
                session
                    .set_controls(HarnessCommand::SetApprovalPolicy {
                        policy: ApprovalPolicy::FullAccess
                    })
                    .await
                    .is_err()
            );
        }
    }
    assert_eq!(
        session.controls.lock().await.policy,
        Some(ApprovalPolicy::OnRequest)
    );
    for policy in [ApprovalPolicy::Untrusted, ApprovalPolicy::Never] {
        assert!(crate::launch::plan_permission_mode(policy).is_err());
    }
}

async fn session() -> (
    ScriptedBackend,
    orch_runtime::RuntimeProcessId,
    ClaudeSession,
) {
    let backend = ScriptedBackend::new(BackendKind::Local, [ProcessScript::default()]);
    let process = backend
        .spawn(LaunchSpec::new("fake", "/workspace", "/home/agent"))
        .await
        .unwrap();
    let id = process.id().clone();
    let session = ClaudeSession::new(
        gatehouse_wire::SessionId::new(),
        process,
        1024 * 1024,
        std::time::Duration::from_millis(10),
    )
    .unwrap();
    (backend, id, session)
}
