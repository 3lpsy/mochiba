use super::*;
use orch_runtime::{BackendKind, ExecutionBackend, LaunchSpec};
use orch_testkit::{ProcessScript, ScriptedBackend};
use serde_json::{Value, json};

#[tokio::test]
async fn model_change_requires_matching_native_ack() {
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
    session.select_model("claude-next".into()).await.unwrap();
    assert!(session.select_model("claude-other".into()).await.is_err());
    let writes = backend.writes(&id).await.unwrap();
    let request: Value = serde_json::from_slice(&writes[0]).unwrap();
    assert_eq!(
        request["request"],
        json!({"subtype":"set_model", "model":"claude-next"})
    );
    for (request_id, expected) in [
        (json!("unknown"), None),
        (
            request["request_id"].clone(),
            Some(HarnessEvent::ModelChanged {
                model: "claude-next".into(),
            }),
        ),
    ] {
        let bytes = serde_json::to_vec(&json!({"type":"control_response","response":{"subtype":"success","request_id":request_id}})).unwrap();
        let output = ClaudeOutput::decode(&bytes, 1024).unwrap();
        assert_eq!(session.model_response(&output).await, expected);
    }
}
