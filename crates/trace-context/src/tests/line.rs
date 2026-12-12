//! The one line a unit logs when it ends, read back through the logging crate's JSON writer.

use std::time::Duration;

use gatehouse_logging::{Config, Console};
use serde_json::Value;

use crate::{
    Operation, Unit, note_peer, note_resends, note_status, note_upstream_code, operation_result,
    set_slow_outbound_threshold, slow_outbound_threshold, traceparent,
};

// The slow threshold is one setting for the process, so tests that read a line wait in turn.
static LINES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Every line logged while the guard lives, as JSON objects in a private file.
struct Capture {
    _directory: tempfile::TempDir,
    path: std::path::PathBuf,
    _guard: tracing::subscriber::DefaultGuard,
}

fn capture() -> Capture {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("log");
    let subscriber = gatehouse_logging::subscriber(Config {
        filter: "debug".into(),
        file: Some(path.clone()),
        json: true,
        console: Console::Stderr,
    })
    .unwrap();
    Capture {
        _directory: directory,
        path,
        _guard: tracing::subscriber::set_default(subscriber),
    }
}

impl Capture {
    fn lines(&self) -> Vec<Value> {
        std::fs::read_to_string(&self.path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

fn level(line: &Value) -> &str {
    line["level"].as_str().unwrap()
}

fn message(line: &Value) -> &str {
    line["message"].as_str().unwrap()
}

/// A field of the line itself, or of the unit's span it was logged in.
fn text<'a>(line: &'a Value, field: &str) -> Option<&'a str> {
    line.get(field)
        .or_else(|| line["span"].get(field))
        .and_then(Value::as_str)
}

#[tokio::test]
async fn a_failed_outbound_call_is_one_warning_with_what_it_noted() {
    let _turn = LINES.lock().await;
    let capture = capture();
    let unit = Unit::new(Operation::SpeechSynthesize)
        .with_model("local/model:q4")
        .with_session("session-1")
        .with_run("run-1");
    let failed: Result<(), &str> = unit
        .run_result(async {
            note_peer("speech.example:8443", Some("/v1/audio/speech"));
            note_status(503);
            note_resends(2);
            note_upstream_code("rate_limit_exceeded");
            Err("the speech service answered 503")
        })
        .await;
    assert!(failed.is_err());
    let lines = capture.lines();
    let [line] = &lines[..] else {
        panic!("one call is one line: {lines:?}");
    };
    assert_eq!(
        (level(line), message(line)),
        ("WARN", "outbound call failed")
    );
    assert_eq!(text(line, "op"), Some("speech.synthesize"));
    assert_eq!(text(line, "destination"), Some("speech"));
    assert_eq!(text(line, "peer_host"), Some("speech.example:8443"));
    assert_eq!(text(line, "peer_path"), Some("/v1/audio/speech"));
    assert_eq!(text(line, "upstream_code"), Some("rate_limit_exceeded"));
    assert_eq!(text(line, "error"), Some("the speech service answered 503"));
    assert_eq!(text(line, "session_id"), Some("session-1"));
    assert_eq!(text(line, "run_id"), Some("run-1"));
    assert_eq!(text(line, "model"), Some("local/model:q4"));
    assert_eq!(line["status"], 503);
    assert_eq!(line["attempts"], 3);
    assert!(line["elapsed_ms"].is_u64());
    // No provider is installed, so there is no trace to name.
    assert!(line.get("trace_id").is_none());
}

#[tokio::test]
async fn an_answered_outbound_call_is_one_debug_line_and_a_refusal_a_warning() {
    let _turn = LINES.lock().await;
    let capture = capture();
    let answered: Result<u16, &str> = operation_result(Operation::ForgeCall, async {
        note_peer("forge.example", Some("/api/v1/repos"));
        note_status(200);
        Ok(200)
    })
    .await;
    assert_eq!(answered, Ok(200));
    // The call itself returned, but a redirect is no answer.
    let redirected: Result<u16, &str> = operation_result(Operation::ForgeCall, async {
        note_peer("forge.example", Some("/api/v1/repos"));
        note_status(307);
        Ok(307)
    })
    .await;
    assert_eq!(redirected, Ok(307));
    let lines = capture.lines();
    let [fine, refused] = &lines[..] else {
        panic!("two calls are two lines: {lines:?}");
    };
    assert_eq!(
        (level(fine), message(fine)),
        ("DEBUG", "outbound call finished")
    );
    assert_eq!(fine["attempts"], 1);
    assert_eq!(
        (level(refused), message(refused)),
        ("WARN", "outbound call failed")
    );
    assert_eq!(refused["status"], 307);
    assert_eq!(text(refused, "destination"), Some("forge"));
    assert!(refused.get("error").is_none());
}

#[tokio::test]
async fn a_peer_with_a_credential_or_a_query_is_never_on_the_line() {
    let _turn = LINES.lock().await;
    let capture = capture();
    Unit::new(Operation::OidcToken)
        .run(async {
            // Userinfo is no host, and a query is no path.
            note_peer("planted-user:planted-secret@idp.example", Some("/token"));
            note_status(200);
        })
        .await;
    Unit::new(Operation::OidcToken)
        .run(async {
            note_peer("idp.example", Some("/token?code=planted-secret"));
            note_upstream_code("a message that quotes planted-secret");
            note_status(200);
        })
        .await;
    let lines = capture.lines();
    let [first, second] = &lines[..] else {
        panic!("two calls are two lines: {lines:?}");
    };
    assert!(first.get("peer_host").is_none());
    assert_eq!(text(second, "peer_host"), Some("idp.example"));
    assert!(second.get("peer_path").is_none());
    for line in &lines {
        let all = line.to_string();
        assert!(!all.contains("planted"), "a secret was logged: {all}");
    }
}

#[tokio::test]
async fn an_outbound_call_dropped_mid_flight_says_it_was_cancelled() {
    let _turn = LINES.lock().await;
    let capture = capture();
    let call = Unit::new(Operation::KubernetesRequest).run(async {
        note_peer("cluster.example", None);
        std::future::pending::<()>().await;
    });
    // The deadline of a request drops its work the same way.
    let waited = tokio::time::timeout(Duration::from_millis(20), call).await;
    assert!(waited.is_err());
    let lines = capture.lines();
    let [line] = &lines[..] else {
        panic!("one call is one line: {lines:?}");
    };
    assert_eq!(
        (level(line), message(line)),
        ("WARN", "outbound call cancelled")
    );
    assert_eq!(text(line, "op"), Some("kubernetes.request"));
    assert_eq!(text(line, "peer_host"), Some("cluster.example"));
}

#[tokio::test]
async fn a_slow_outbound_call_is_warned_about_above_the_threshold_only() {
    let _turn = LINES.lock().await;
    let capture = capture();
    let before = slow_outbound_threshold();
    set_slow_outbound_threshold(Duration::from_millis(5));
    Unit::new(Operation::OidcToken)
        .run(async {
            note_status(200);
            tokio::time::sleep(Duration::from_millis(25)).await;
        })
        .await;
    set_slow_outbound_threshold(Duration::ZERO);
    Unit::new(Operation::OidcToken)
        .run(async {
            note_status(200);
            tokio::time::sleep(Duration::from_millis(25)).await;
        })
        .await;
    set_slow_outbound_threshold(before);
    let lines = capture.lines();
    let [slow, unjudged] = &lines[..] else {
        panic!("two calls are two lines: {lines:?}");
    };
    assert_eq!((level(slow), message(slow)), ("WARN", "slow outbound call"));
    assert_eq!(slow["slow_outbound_ms"], 5);
    assert_eq!(message(unjudged), "outbound call finished");
}

#[tokio::test]
async fn work_inside_the_process_keeps_its_debug_line_and_names_its_session() {
    let _turn = LINES.lock().await;
    let capture = capture();
    Unit::new(Operation::GoalAdvance)
        .with_session("session-1")
        .with_run("run-7")
        .run(async {
            tracing::info!(advanced = 0_u64, "goal checked");
        })
        .await;
    let lines = capture.lines();
    let [inside, closing] = &lines[..] else {
        panic!("the unit's own line follows what it logged: {lines:?}");
    };
    assert_eq!(text(inside, "op"), Some("goal.advance"));
    assert_eq!(text(inside, "session_id"), Some("session-1"));
    assert_eq!(text(inside, "run_id"), Some("run-7"));
    assert_eq!(
        (level(closing), message(closing)),
        ("DEBUG", "operation finished")
    );
    assert_eq!(closing["failed"], false);
    // With no provider there is nothing to hand an upstream either.
    assert_eq!(traceparent(), None);
}

#[tokio::test]
async fn spawned_work_keeps_the_units_log_fields() {
    let _turn = LINES.lock().await;
    let capture = capture();
    Unit::new(Operation::SessionStart)
        .with_session("session-1")
        .run(async {
            tokio::spawn(crate::in_current_context(async {
                tracing::info!("carried");
            }))
            .await
            .unwrap();
        })
        .await;
    let lines = capture.lines();
    let carried = lines
        .iter()
        .find(|line| message(line) == "carried")
        .unwrap();
    assert_eq!(text(carried, "op"), Some("session.start"));
    assert_eq!(text(carried, "session_id"), Some("session-1"));
}
