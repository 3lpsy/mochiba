use opentelemetry_sdk::error::OTelSdkError;

/// The export failures since the last batch that went through. One outage is one warning
/// when it begins, one more each time its length doubles, and one line when it ends.
#[derive(Debug, Default)]
pub(crate) struct Outage {
    failed_batches: u64,
    dropped_spans: u64,
}

/// Why a batch did not reach the collector, in a few words. Never a header or a URL.
pub(crate) fn reason(error: &OTelSdkError) -> String {
    if let OTelSdkError::InternalFailure(text) = error {
        text.clone()
    } else if matches!(error, OTelSdkError::Timeout(_)) {
        "no answer within the export deadline".to_owned()
    } else {
        "the exporter is shut down".to_owned()
    }
}

impl Outage {
    /// A batch of `spans` was lost. `host` is the collector's, as configured.
    pub(crate) fn failed(&mut self, host: &str, error: &OTelSdkError, spans: u64) {
        self.failed_batches += 1;
        self.dropped_spans += spans;
        if self.failed_batches.is_power_of_two() {
            tracing::warn!(
                endpoint_host = host,
                reason = %reason(error),
                failed_batches = self.failed_batches,
                dropped_spans = self.dropped_spans,
                "Telemetry export failed"
            );
        }
    }

    /// A batch went through: says so once if batches before it were lost.
    pub(crate) fn exported(&mut self, host: &str) {
        if self.failed_batches > 0 {
            tracing::info!(
                endpoint_host = host,
                failed_batches = self.failed_batches,
                dropped_spans = self.dropped_spans,
                "Telemetry export recovered"
            );
            *self = Self::default();
        }
    }

    #[cfg(test)]
    pub(crate) fn failed_batches(&self) -> u64 {
        self.failed_batches
    }
}

#[cfg(test)]
#[path = "tests/outage.rs"]
mod tests;
