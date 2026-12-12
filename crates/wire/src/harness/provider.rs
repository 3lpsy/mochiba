use std::fmt;

use serde::{Deserialize, Serialize};

use crate::validation::ValidationBuilder;
use crate::{EnsureValid, ValidationErrors};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProviderSessionId(String);

impl ProviderSessionId {
    pub fn parse(value: impl Into<String>) -> Result<Self, ValidationErrors> {
        let value = value.into();
        let id = Self(value);
        id.ensure_valid()?;
        Ok(id)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProviderSessionId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl EnsureValid for ProviderSessionId {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.text(&self.0, "provider_session_id", 512);
        validation.finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanningMethod {
    CollaborationMode,
    PermissionMode,
    PlanAgent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planning_method: Option<PlanningMethod>,
    #[serde(default)]
    pub is_resume_supported: bool,
    #[serde(default)]
    pub is_steering_supported: bool,
    #[serde(default)]
    pub is_resize_supported: bool,
    #[serde(default)]
    pub models: Vec<String>,
}
