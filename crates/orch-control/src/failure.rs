use serde::{Deserialize, Serialize};

/// Fixed categories cross the control plane; provider-controlled error text does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssignmentFailure {
    Expired,
    Interrupted,
    SessionUnavailable,
    CapacityExhausted,
    CredentialAccess,
    AssetDelivery,
    NetworkPolicy,
    HarnessProtocol,
    HarnessTimeout,
    Runtime,
    Denied,
    Failed,
}

impl AssignmentFailure {
    pub fn message(self) -> &'static str {
        match self {
            Self::Expired => {
                "The request expired before the orchestrator handled it. Submit it again."
            }
            Self::Interrupted => {
                "The orchestrator restarted while handling this request. Start a new session."
            }
            Self::SessionUnavailable => {
                "The harness session is unavailable. Check its startup error and start a new session."
            }
            Self::CapacityExhausted => "The orchestrator has no available session capacity.",
            Self::CredentialAccess => {
                "The harness credentials could not be delivered. Check the account credential and its grants."
            }
            Self::AssetDelivery => {
                "Managed remote assets could not be fetched or verified for this session."
            }
            Self::NetworkPolicy => "The runtime could not apply the session network policy.",
            Self::HarnessProtocol => {
                "The harness rejected the request or returned an incompatible response. Check orchestrator logs for the failed operation."
            }
            Self::HarnessTimeout => {
                "The harness did not respond before the timeout. Check runtime connectivity and orchestrator logs."
            }
            Self::Runtime => {
                "The harness process could not be started or reached. Check the runtime and executable configuration."
            }
            Self::Denied => "The request is not allowed by the current session policy or state.",
            Self::Failed => {
                "The orchestrator could not complete the request. Check its logs for details."
            }
        }
    }

    pub(crate) fn from_core(error: &orch_core::CoreError) -> Self {
        use orch_core::CoreError;
        use orch_driver::DriverError;
        match error {
            CoreError::SessionUnavailable => Self::SessionUnavailable,
            CoreError::CapacityExhausted => Self::CapacityExhausted,
            CoreError::Secret(_) | CoreError::AssetFetch(orch_assets::AssetFetchError::Denied) => {
                Self::CredentialAccess
            }
            CoreError::AssetFetch(
                orch_assets::AssetFetchError::Unavailable
                | orch_assets::AssetFetchError::Installation,
            ) => Self::AssetDelivery,
            CoreError::Network(_) => Self::NetworkPolicy,
            CoreError::Driver(DriverError::Timeout(_)) => Self::HarnessTimeout,
            CoreError::Driver(DriverError::Protocol { .. }) => Self::HarnessProtocol,
            CoreError::Driver(DriverError::Runtime(_) | DriverError::Closed(_)) => Self::Runtime,
            CoreError::AssetFetch(orch_assets::AssetFetchError::Invalid)
            | CoreError::Unauthorized(_)
            | CoreError::Conflict(_) => Self::Denied,
            _ => Self::Failed,
        }
    }
}
