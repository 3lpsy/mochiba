use super::{
    super::model::Result,
    model::{CANARIES, Trace},
};
use serde_json::Value;
use std::collections::BTreeMap;

pub const COUNTERS: [&str; 7] = [
    "queued_spans",
    "exported_spans",
    "dropped_spans",
    "failed_batches",
    "failed_batch_spans",
    "pending_spans",
    "shutdown_timeouts",
];
pub type Counters = BTreeMap<String, u64>;

pub fn verify(
    log: &[u8],
    identity: &Trace,
    positive: bool,
    credentials: &[String],
) -> Result<Counters> {
    ensure_private(log, credentials)?;
    let rows = log
        .split(|byte| *byte == b'\n')
        .filter(|line| line.first() == Some(&b'{'))
        .map(serde_json::from_slice)
        .collect::<std::result::Result<Vec<Value>, _>>()?;
    if !rows.iter().any(|row| {
        row["trace_id"] == identity.trace_id
            && row["span_id"] == identity.span_id
            && row["message"] == "request completed"
            && row["status"] == 404
    }) {
        return Err("backend JSON completion did not match resource trace".into());
    }
    let stopped: Vec<_> = rows
        .iter()
        .filter(|row| row["message"] == "Telemetry stopped")
        .collect();
    if stopped.len() != 1 {
        return Err("one bounded exporter shutdown record required".into());
    }
    let mut result = Counters::new();
    for key in COUNTERS {
        result.insert(
            key.to_owned(),
            stopped[0][key]
                .as_u64()
                .ok_or("nonnegative exporter shutdown counter required")?,
        );
    }
    if positive {
        positive_counters(&result)?;
    } else if result["queued_spans"] == 0
        || result["failed_batches"] == 0
        || ["exported_spans", "pending_spans", "shutdown_timeouts"]
            .iter()
            .any(|key| result[*key] != 0)
    {
        return Err("untrusted collector must fail closed and finish draining".into());
    }
    Ok(result)
}

pub fn ensure_private(log: &[u8], credentials: &[String]) -> Result {
    if CANARIES.iter().any(|value| {
        log.windows(value.len())
            .any(|block| block == value.as_bytes())
    }) || credentials
        .iter()
        .filter(|value| !value.is_empty())
        .any(|value| {
            log.windows(value.len())
                .any(|block| block == value.as_bytes())
        })
    {
        return Err("private browser data reached backend logs".into());
    }
    Ok(())
}

pub fn positive_counters(result: &Counters) -> Result {
    if result.len() != COUNTERS.len()
        || COUNTERS.iter().any(|key| !result.contains_key(*key))
        || result["queued_spans"] == 0
        || result["queued_spans"] != result["exported_spans"]
        || COUNTERS[2..].iter().any(|key| result[*key] != 0)
    {
        return Err(format!(
            "trusted exporter must deliver every queued span and finish draining: {result:?}"
        )
        .into());
    }
    Ok(())
}
