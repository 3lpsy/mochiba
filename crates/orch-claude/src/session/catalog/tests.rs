use super::*;
use orch_runtime::{BackendKind, ExecutionBackend, LaunchSpec};
use orch_testkit::{ProcessScript, ScriptedBackend};
use serde_json::{Value, json};

#[tokio::test]
async fn discovers_account_models_from_correlated_initialization_response() {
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
    session.request_catalog().await.unwrap();
    let writes = backend.writes(&id).await.unwrap();
    let request: Value = serde_json::from_slice(&writes[0]).unwrap();
    assert_eq!(request["request"]["subtype"], "initialize");
    for (request_id, matches) in [
        (json!("unrelated"), false),
        (request["request_id"].clone(), true),
    ] {
        let output = ClaudeOutput::decode(&serde_json::to_vec(&json!({"type":"control_response", "response":{
            "subtype":"success", "request_id":request_id,
            "response":{"models":[{"value":"sonnet"},{"value":"opus"},{"value":"haiku"},{"value":"sonnet"}]}
        }})).unwrap(), 4096).unwrap();
        assert_eq!(
            session.catalog_response(&output).await,
            matches.then(|| HarnessEvent::ModelsAvailable {
                models: vec!["sonnet".into(), "opus".into(), "haiku".into()]
            })
        );
    }
}
