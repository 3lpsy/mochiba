use super::*;

#[test]
fn configuration_validates_filters_and_selects_service_override() {
    let cfg = Config::from_lookup("ORCH", |key| match key {
        "ORCH_LOG" => Some("debug".into()),
        "RUST_LOG" => Some("error".into()),
        _ => None,
    })
    .unwrap();
    assert!(cfg.filter.ends_with(",debug"));
    assert!(Config::from_lookup("GATEHOUSE", |_| Some("gatehouse=invalid".into())).is_err());
}

#[test]
fn file_output_appends_and_filters_debug() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("logs/server.log");
    for _ in 0..2 {
        let subscriber = subscriber(Config {
            filter: "info".into(),
            console: Console::Stdout,
            json: false,
            file: Some(path.clone()),
        })
        .unwrap();
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(reason = "origin_mismatch", "browser request rejected");
            tracing::debug!("hidden debug event");
        });
    }
    let output = std::fs::read_to_string(path).unwrap();
    assert_eq!(output.matches("origin_mismatch").count(), 2);
    assert!(!output.contains("hidden debug event"));
}

#[test]
fn application_debug_keeps_dependency_requests_private() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("log");
    let mut config = Config::from_lookup("GATEHOUSE", |key| {
        (key == "GATEHOUSE_LOG").then(|| "debug".into())
    })
    .unwrap();
    config.file = Some(path.clone());
    tracing::subscriber::with_default(subscriber(config).unwrap(), || {
        tracing::debug!(target: "gatehouse_server", "application diagnostic");
        tracing::debug!(target: "reqwest", "secret URL");
        tracing::debug!(target: "rustls", "secret TLS payload");
        tracing::debug!(target: "sqlx::query", "secret database row");
    });
    let log = std::fs::read_to_string(path).unwrap();
    assert!(log.contains("application diagnostic"));
    assert!(!log.contains("secret"));
}

#[cfg(unix)]
#[test]
fn log_file_rejects_symlinks_and_uses_private_permissions() {
    use std::os::unix::{fs::PermissionsExt, fs::symlink};
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("target");
    std::fs::write(&target, "unchanged").unwrap();
    let link = directory.path().join("link");
    symlink(&target, &link).unwrap();
    assert!(
        subscriber(Config {
            filter: "info".into(),
            console: Console::Stdout,
            json: false,
            file: Some(link)
        })
        .is_err()
    );
    assert_eq!(std::fs::read_to_string(target).unwrap(), "unchanged");
    let path = directory.path().join("private");
    let _subscriber = subscriber(Config {
        filter: "info".into(),
        console: Console::Stdout,
        json: false,
        file: Some(path.clone()),
    })
    .unwrap();
    assert_eq!(
        std::fs::metadata(path).unwrap().permissions().mode() & 0o077,
        0
    );
}

#[test]
fn json_ids_come_from_context_and_never_from_event_fields() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("log");
    let subscriber = subscriber(Config {
        filter: "info".into(),
        console: Console::Stdout,
        json: true,
        file: Some(path.clone()),
    })
    .unwrap();
    let mut headers = http::HeaderMap::new();
    headers.insert(
        "traceparent",
        "00-0123456789abcdef0123456789abcdef-0123456789abcdef-01"
            .parse()
            .unwrap(),
    );
    tracing::subscriber::with_default(subscriber, || {
        {
            let _context = gatehouse_trace_context::parent(&headers).attach();
            tracing::info!(
                trace_id = "forged",
                span_id = "forged",
                trace_flags = 99,
                "safe diagnostic"
            );
        }
        tracing::info!(
            trace_id = "forged",
            span_id = "forged",
            trace_flags = 99,
            "outside request"
        );
    });
    let lines: Vec<serde_json::Value> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines[0]["trace_id"], "0123456789abcdef0123456789abcdef");
    assert_eq!(lines[0]["span_id"], "0123456789abcdef");
    assert_eq!(lines[0]["trace_flags"], 1);
    for key in ["trace_id", "span_id", "trace_flags"] {
        assert!(lines[1].get(key).is_none());
    }
}

#[test]
fn slow_thresholds_default_and_refuse_what_is_not_a_bounded_count() {
    let defaults = SlowThresholds::from_lookup("GATEHOUSE", |_| None).unwrap();
    assert_eq!(defaults, SlowThresholds::default());
    let set = SlowThresholds::from_lookup("ORCH", |key| match key {
        "ORCH_LOG_SLOW_QUERY_MS" => Some("0".into()),
        "ORCH_LOG_SLOW_OUTBOUND_MS" => Some("5000".into()),
        _ => None,
    })
    .unwrap();
    assert_eq!(
        (set.query_ms, set.outbound_ms, set.request_ms),
        (0, 5000, 1000)
    );
    for refused in ["-1", "fast", "600001"] {
        let read = SlowThresholds::from_lookup("GATEHOUSE", |key| {
            (key == "GATEHOUSE_LOG_SLOW_REQUEST_MS").then(|| refused.to_owned())
        });
        assert!(read.is_err(), "{refused}");
    }
}
