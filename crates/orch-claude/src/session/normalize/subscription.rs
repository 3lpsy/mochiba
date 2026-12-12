use std::time::{SystemTime, UNIX_EPOCH};

use gatehouse_wire::{
    AccountUsageObservation, AccountUsageState, AccountUsageWindow, HarnessEvent, HarnessKind,
};
use orch_driver::DriverError;
use serde_json::Value;

use super::common::NormalizeResult;
use crate::session::state::SessionState;

pub(super) fn normalize(state: &SessionState, raw: &Value) -> Result<NormalizeResult, DriverError> {
    let session = raw
        .get("session_id")
        .and_then(Value::as_str)
        .ok_or_else(invalid)?;
    state.ensure_provider_session(session)?;
    let info = raw
        .get("rate_limit_info")
        .and_then(Value::as_object)
        .ok_or_else(invalid)?;
    let window_name = match info.get("rateLimitType").filter(|value| !value.is_null()) {
        Some(value) => value.as_str().ok_or_else(invalid)?,
        None => "subscription",
    };
    let used = info
        .get("utilization")
        .filter(|value| !value.is_null())
        .map(basis_points)
        .transpose()?;
    let resets_at_unix_ms = info
        .get("resetsAt")
        .filter(|value| !value.is_null())
        .map(|value| {
            value
                .as_u64()
                .and_then(|seconds| seconds.checked_mul(1000))
                .ok_or_else(invalid)
        })
        .transpose()?;
    let observed_at_unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| invalid())?
        .as_millis()
        .try_into()
        .map_err(|_| invalid())?;
    let observation = AccountUsageObservation {
        // Claude's stream does not identify the billing account; never merge sessions by assumption.
        account_ref: format!("claude-session:{session}"),
        adapter_revision: "claude-rate-limit-v1".into(),
        state: AccountUsageState::Available,
        observed_at_unix_ms,
        windows: vec![AccountUsageWindow {
            name: window_name.to_owned(),
            unit: "basis_points".into(),
            allowance: used.map(|_| 10_000),
            used,
            remaining: used.map(|value| 10_000 - value),
            resets_at_unix_ms,
        }],
    };
    Ok(NormalizeResult::events(vec![
        HarnessEvent::AccountUsageObserved { observation },
    ]))
}

#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn basis_points(value: &Value) -> Result<u64, DriverError> {
    let fraction = value
        .as_f64()
        .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
        .ok_or_else(invalid)?;
    // The validated fraction rounds into the bounded 0..=10000 integer range.
    Ok((fraction * 10_000.0).round() as u64)
}

fn invalid() -> DriverError {
    DriverError::protocol(HarnessKind::Claude, "invalid subscription usage metadata")
}
