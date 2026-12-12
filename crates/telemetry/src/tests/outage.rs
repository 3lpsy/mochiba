use std::time::Duration;

use gatehouse_logging::{Config, Console};
use opentelemetry_sdk::error::OTelSdkError;
use serde_json::Value;

use super::Outage;

#[test]
fn an_outage_is_a_few_lines_that_say_where_why_and_how_much() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("log");
    let subscriber = gatehouse_logging::subscriber(Config {
        filter: "info".into(),
        file: Some(path.clone()),
        json: true,
        console: Console::Stderr,
    })
    .unwrap();
    let mut outage = Outage::default();
    tracing::subscriber::with_default(subscriber, || {
        // Nothing was lost, so there is nothing to recover from.
        outage.exported("collector.example");
        let refused = OTelSdkError::InternalFailure("the collector answered 503".to_owned());
        for _ in 0..9 {
            outage.failed("collector.example", &refused, 32);
        }
        outage.failed(
            "collector.example",
            &OTelSdkError::Timeout(Duration::from_secs(2)),
            4,
        );
        assert_eq!(outage.failed_batches(), 10);
        outage.exported("collector.example");
        outage.exported("collector.example");
    });
    let lines: Vec<Value> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    // Batches 1, 2, 4 and 8 of ten are said, then the recovery, once.
    let said: Vec<(&str, &str, u64)> = lines
        .iter()
        .map(|line| {
            (
                line["level"].as_str().unwrap(),
                line["message"].as_str().unwrap(),
                line["failed_batches"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        said,
        vec![
            ("WARN", "Telemetry export failed", 1),
            ("WARN", "Telemetry export failed", 2),
            ("WARN", "Telemetry export failed", 4),
            ("WARN", "Telemetry export failed", 8),
            ("INFO", "Telemetry export recovered", 10),
        ]
    );
    assert_eq!(lines[0]["endpoint_host"], "collector.example");
    assert_eq!(lines[0]["reason"], "the collector answered 503");
    assert_eq!(lines[0]["dropped_spans"], 32);
    assert_eq!(lines[4]["dropped_spans"], 292);
    assert_eq!(outage.failed_batches(), 0);
}
