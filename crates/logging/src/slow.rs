use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::Error;

/// The largest threshold a setting may name: ten minutes.
const SLOW_LIMIT_MS: u64 = 600_000;

static SLOW_REQUEST_MS: AtomicU64 = AtomicU64::new(1_000);

/// What counts as slow and is warned about, from `<PREFIX>_LOG_SLOW_{REQUEST,QUERY,OUTBOUND}_MS`.
/// Zero never warns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlowThresholds {
    pub request_ms: u64,
    pub query_ms: u64,
    pub outbound_ms: u64,
}

impl Default for SlowThresholds {
    fn default() -> Self {
        Self {
            request_ms: 1_000,
            query_ms: 200,
            outbound_ms: 30_000,
        }
    }
}

impl SlowThresholds {
    pub fn from_env(prefix: &str) -> Result<Self, Error> {
        Self::from_lookup(prefix, |name| std::env::var(name).ok())
    }

    pub fn from_lookup(prefix: &str, get: impl Fn(&str) -> Option<String>) -> Result<Self, Error> {
        let defaults = Self::default();
        let read = |name: &str, default: u64| -> Result<u64, Error> {
            let Some(value) =
                get(&format!("{prefix}_LOG_SLOW_{name}_MS")).filter(|v| !v.is_empty())
            else {
                return Ok(default);
            };
            match value.parse::<u64>() {
                Ok(ms) if ms <= SLOW_LIMIT_MS => Ok(ms),
                _ => Err(format!("LOG_SLOW_{name}_MS must be 0 to {SLOW_LIMIT_MS}").into()),
            }
        };
        Ok(Self {
            request_ms: read("REQUEST", defaults.request_ms)?,
            query_ms: read("QUERY", defaults.query_ms)?,
            outbound_ms: read("OUTBOUND", defaults.outbound_ms)?,
        })
    }

    /// Makes these the process's thresholds: the request log's, every database's and every
    /// outbound call's.
    pub fn apply(self) {
        SLOW_REQUEST_MS.store(self.request_ms, Ordering::Relaxed);
        gatehouse_trace_context::set_slow_query_threshold(Duration::from_millis(self.query_ms));
        gatehouse_trace_context::set_slow_outbound_threshold(Duration::from_millis(
            self.outbound_ms,
        ));
    }
}

/// A request slower than this is warned about; zero never warns.
pub fn slow_request_threshold() -> Duration {
    Duration::from_millis(SLOW_REQUEST_MS.load(Ordering::Relaxed))
}
