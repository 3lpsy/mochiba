//! Safe browser persistence for new-session launch preferences.

use gatehouse_wire::{ActorId, ApprovalPolicy};
use serde::{Deserialize, Serialize};

use super::storage::{BrowserStorage, SCHEMA_VERSION, StorageBackend, key_launch_prefs};
use crate::LaunchPreferences;

/// Persisted launch bar preferences; omits implicit profile and billing account selection across reloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedLaunchPreferences {
    pub version: u32,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub workspace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default)]
    pub is_profile_explicit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_policy: Option<ApprovalPolicy>,
    #[serde(default)]
    pub harness: String,
    #[serde(default)]
    pub acp_agent_id: String,
}

impl PersistedLaunchPreferences {
    pub fn from_preferences(prefs: &LaunchPreferences) -> Self {
        // Persist profile only when explicitly chosen so server default profile stays authoritative.
        // Omit billing account / runtime-default override across reloads so multiple accounts require explicit choice.
        let explicit_profile =
            (prefs.is_profile_explicit && !prefs.profile.is_empty()).then(|| prefs.profile.clone());
        Self {
            version: SCHEMA_VERSION,
            model: prefs.model.clone(),
            workspace: prefs.workspace.clone(),
            is_profile_explicit: explicit_profile.is_some(),
            profile: explicit_profile,
            approval_policy: prefs.approval_policy,
            harness: prefs.harness.clone(),
            acp_agent_id: prefs.acp_agent_id.clone(),
        }
    }

    pub fn into_preferences(self) -> LaunchPreferences {
        let is_profile_explicit = self.is_profile_explicit && self.profile.is_some();
        let profile = if is_profile_explicit {
            self.profile.unwrap_or_default()
        } else {
            String::new()
        };
        let harness = if self.harness.trim().is_empty() {
            "claude".to_owned()
        } else {
            self.harness
        };
        LaunchPreferences {
            account: String::new(),
            is_runtime_account_explicit: false,
            model: self.model,
            workspace: self.workspace,
            profile,
            is_profile_explicit,
            approval_policy: self.approval_policy,
            harness,
            acp_agent_id: self.acp_agent_id,
        }
    }
}

pub fn load_launch_preferences(actor_id: ActorId) -> LaunchPreferences {
    load_launch_preferences_with(&BrowserStorage, actor_id)
}

pub fn load_launch_preferences_with(
    backend: &impl StorageBackend,
    actor_id: ActorId,
) -> LaunchPreferences {
    backend
        .get(&key_launch_prefs(actor_id))
        .and_then(|raw| serde_json::from_str::<PersistedLaunchPreferences>(&raw).ok())
        .filter(|prefs| prefs.version == SCHEMA_VERSION)
        .map_or_else(
            LaunchPreferences::default,
            PersistedLaunchPreferences::into_preferences,
        )
}

pub fn save_launch_preferences(actor_id: ActorId, prefs: &LaunchPreferences) {
    let mut storage = BrowserStorage;
    save_launch_preferences_with(&mut storage, actor_id, prefs);
}

pub fn save_launch_preferences_with(
    backend: &mut impl StorageBackend,
    actor_id: ActorId,
    prefs: &LaunchPreferences,
) {
    let dto = PersistedLaunchPreferences::from_preferences(prefs);
    if let Ok(json) = serde_json::to_string(&dto) {
        let _ = backend.set(&key_launch_prefs(actor_id), &json);
    }
}
