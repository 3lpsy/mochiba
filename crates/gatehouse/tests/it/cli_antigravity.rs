#![cfg(target_os = "linux")]

use gatehouse_wire::{EventEnvelope, HarnessEvent};
use std::time::Duration;
use tokio::process::Command;

#[tokio::test]
async fn starts_the_configured_acp_process_with_a_scoped_gemini_key() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let agy = dir.path().join("agy");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_gatehouse-mock-provider"), &agy).unwrap();
    let config = dir.path().join("worker.toml");
    std::fs::write(&config, format!(
        "[orchestrator]\ndata_dir = {}\nallowed_workspace_roots = [{}]\n[harness.antigravity]\nenabled = true\nexecutable = {}\n",
        serde_json::to_string(&dir.path().join("state")).unwrap(),
        serde_json::to_string(&workspace).unwrap(),
        serde_json::to_string(&agy).unwrap(),
    )).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_gatehouse"));
    cmd.env_clear()
        .env("GEMINI_API_KEY", "fixture-gemini-key")
        .env("OPENAI_API_KEY", "unrelated-test-key")
        .args(["orchestrator", "--config"])
        .arg(config)
        .args([
            "run",
            "antigravity",
            "--credential-env",
            "GEMINI_API_KEY",
            "--interactive",
            "--model",
            "gemini-fixture",
            "--prompt",
            "Hello from the workbench",
            "--workspace",
        ])
        .stdin(std::process::Stdio::null())
        .arg(workspace)
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(15), cmd.output())
        .await
        .unwrap()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let events = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<EventEnvelope>(line).unwrap().event)
        .collect::<Vec<_>>();
    assert!(events.iter().any(|event| matches!(event, HarnessEvent::Ready { capabilities, .. } if capabilities.is_resume_supported && capabilities.planning_method.is_some() && capabilities.models == ["gemini-fixture"])));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, HarnessEvent::ApprovalRequested { .. }))
    );
    assert!(events.iter().any(|event| matches!(event, HarnessEvent::TextDelta {text,..} if text == "Hello from the workbench")));
    assert!(events.iter().any(|event| matches!(
        event,
        HarnessEvent::TurnCompleted {
            is_success: true,
            ..
        }
    )));
}
