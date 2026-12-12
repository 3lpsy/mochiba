#![cfg(target_os = "linux")]

use std::path::PathBuf;
use std::process::Output;
use std::time::Duration;

use gatehouse_wire::{AssetKind, AssetPlacement, EventEnvelope, HarnessEvent, ResolvedAsset};
use serde_json::Value;
use tokio::process::Command;

struct Fixture {
    temporary: tempfile::TempDir,
    workspace: PathBuf,
    configuration: PathBuf,
    manifest: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let workspace = temporary.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        // The file name selects the mock's protocol. A link, not a copy: a copy open for
        // writing leaks into a parallel test's fork, and its exec then fails with ETXTBSY.
        let executable = temporary.path().join("claude-cli");
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_gatehouse-mock-provider"), &executable)
            .unwrap();
        let configuration = temporary.path().join("orch.toml");
        std::fs::write(&configuration, format!(
            "[orchestrator]\nbackend = 'local'\ndata_dir = {}\nallowed_workspace_roots = [{}]\nshutdown_grace_ms = 1000\n[harness.codex]\nenabled = false\n[harness.opencode]\nenabled = false\n[harness.claude]\nexecutable = {}\n",
            serde_json::to_string(&temporary.path().join("state")).unwrap(),
            serde_json::to_string(&workspace).unwrap(),
            serde_json::to_string(&executable).unwrap(),
        )).unwrap();
        let manifest = temporary.path().join("assets.json");
        let assets = [ResolvedAsset::new(
            AssetKind::Instruction,
            AssetPlacement::Home,
            "instructions.txt",
            b"fixture instructions".to_vec(),
        )];
        std::fs::write(&manifest, serde_json::to_vec(&assets).unwrap()).unwrap();
        Self {
            temporary,
            workspace,
            configuration,
            manifest,
        }
    }

    async fn run(&self, prompt: &str) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gatehouse"));
        command
            .env_clear()
            .env("ORCH_UNRELATED_SECRET", "must-not-reach-harness")
            .env("OPENAI_API_KEY", "unrequested-provider-value")
            .env("ANTHROPIC_API_KEY", "mock-provider-value")
            .arg("orchestrator")
            .arg("--config")
            .arg(&self.configuration)
            .args([
                "run",
                "claude",
                "--prompt",
                prompt,
                "--model",
                "fixture-small",
            ])
            .arg("--workspace")
            .arg(&self.workspace)
            .arg("--asset-manifest")
            .arg(&self.manifest)
            .args(["--credential-env", "ANTHROPIC_API_KEY"])
            .kill_on_drop(true);
        tokio::time::timeout(Duration::from_secs(15), command.output())
            .await
            .expect("mocked CLI timed out")
            .expect("CLI could not run")
    }

    fn ensure_capture_and_cleanup(&self) -> Value {
        let capture: Value = serde_json::from_slice(
            &std::fs::read(self.workspace.join("fixture-capture.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(capture["unrelated_seen"], false);
        assert_eq!(capture["credential_received"], true);
        assert_eq!(capture["asset"], "fixture instructions");
        let home = PathBuf::from(capture["home"].as_str().unwrap());
        assert!(home.starts_with(self.temporary.path().join("state/sessions")));
        assert!(!home.exists(), "private session home survived cleanup");
        capture
    }
}

/// Every stdout line of `orchestrator run` must be one event; a log line there breaks consumers.
fn events(output: &Output) -> Vec<EventEnvelope> {
    std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {line}")))
        .collect()
}

#[tokio::test]
async fn cli_runs_mocked_claude_through_local_process_and_journals_usage() {
    let fixture = Fixture::new();
    let output = fixture.run("inspect fixture").await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let capture = fixture.ensure_capture_and_cleanup();
    assert_eq!(
        capture["message"]["message"]["content"][0]["text"],
        "inspect fixture"
    );
    let events = events(&output);
    assert!(events.iter().any(
        |event| matches!(&event.event, HarnessEvent::ModelsAvailable { models }
        if models == &["fixture-small".to_owned(), "fixture-large".to_owned()])
    ));
    assert!(events.iter().any(|event| matches!(&event.event, HarnessEvent::TextDelta { text, .. } if text == "fixture reply")));
    assert!(events.iter().any(|event| matches!(
        event.event,
        HarnessEvent::Usage {
            input_tokens: 7,
            output_tokens: 3,
            ..
        }
    )));
    assert!(
        events
            .iter()
            .any(|event| matches!(event.event, HarnessEvent::UsageObserved { .. }))
    );
    assert!(events.iter().any(|event| matches!(
        event.event,
        HarnessEvent::TurnCompleted {
            is_success: true,
            ..
        }
    )));
    assert!(
        events
            .windows(2)
            .all(|pair| pair[0].sequence < pair[1].sequence)
    );
    assert!(
        fixture
            .temporary
            .path()
            .join("state/sessions/.control/usage.json")
            .is_file()
    );
}

#[tokio::test]
async fn invalid_native_protocol_fails_and_removes_private_home() {
    let fixture = Fixture::new();
    let output = fixture.run("invalid-protocol").await;
    assert!(!output.status.success());
    fixture.ensure_capture_and_cleanup();
    assert!(!String::from_utf8_lossy(&output.stderr).contains("mock-provider-value"));
}

// A failed run always logs "process failed" at error level, so the stream split is deterministic.
#[tokio::test]
async fn run_logs_go_to_stderr_and_stdout_stays_jsonl() {
    let fixture = Fixture::new();
    let output = fixture.run("invalid-protocol").await;
    assert!(!output.status.success());
    events(&output);
    assert!(String::from_utf8_lossy(&output.stderr).contains("process failed"));
}

#[tokio::test]
async fn provider_reported_turn_failure_returns_nonzero_and_cleans_up() {
    let fixture = Fixture::new();
    let output = fixture.run("failed-turn").await;
    assert!(!output.status.success());
    fixture.ensure_capture_and_cleanup();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("turn_completed") && stdout.contains("\"is_success\":false"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("mock-provider-value"));
}
