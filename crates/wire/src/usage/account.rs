use crate::validation::ValidationBuilder;
use crate::{EnsureValid, ValidationErrors};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountUsageState {
    Available,
    Stale,
    Unavailable,
    AuthenticationRequired,
}

/// Account identifiers are opaque references, never credentials or login material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountUsageObservation {
    pub account_ref: String,
    pub adapter_revision: String,
    pub state: AccountUsageState,
    pub observed_at_unix_ms: u64,
    pub windows: Vec<AccountUsageWindow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountUsageWindow {
    pub name: String,
    pub unit: String,
    pub allowance: Option<u64>,
    pub used: Option<u64>,
    pub remaining: Option<u64>,
    pub resets_at_unix_ms: Option<u64>,
}

impl EnsureValid for AccountUsageObservation {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.text(&self.account_ref, "account_ref", 256);
        validation.text(&self.adapter_revision, "adapter_revision", 256);
        validation.require(
            self.windows.len() <= 32,
            "windows",
            "too_many",
            "at most 32 windows",
        );
        for window in &self.windows {
            validation.text(&window.name, "windows.name", 128);
            validation.text(&window.unit, "windows.unit", 64);
        }
        validation.finish()
    }
}
