use crate::BoatDeployConfig;
use deployer::{Bootstrap, DeployError};
use serde::{Deserialize, Serialize, Serializer};
use std::{collections::BTreeMap, fmt};
use uuid::Uuid;
use zeroize::Zeroizing;

pub(crate) const LABEL_MANAGED_BY: &str = "mochiba.managed-by";
pub(crate) const LABEL_MANAGED_BY_VALUE: &str = "gatehouse";
pub(crate) const LABEL_COMPUTE_ID: &str = "mochiba.compute-id";
const MAX_SANDBOX_ID_BYTES: usize = 128;

#[derive(Serialize)]
pub(crate) struct CreateSandboxRequest {
    pub(crate) name: String,
    #[serde(rename = "ttlSeconds")]
    pub(crate) ttl_seconds: u64,
    pub(crate) labels: BTreeMap<String, String>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub(crate) sandbox_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) snapshot: Option<String>,
}

impl CreateSandboxRequest {
    pub(crate) fn new(cfg: &BoatDeployConfig, id: Uuid) -> Self {
        let mut labels = BTreeMap::new();
        labels.insert(
            LABEL_MANAGED_BY.to_owned(),
            LABEL_MANAGED_BY_VALUE.to_owned(),
        );
        labels.insert(LABEL_COMPUTE_ID.to_owned(), id.to_string());
        Self {
            name: Bootstrap::machine_name(id),
            ttl_seconds: cfg.effective_ttl_seconds(),
            labels,
            sandbox_type: cfg.sandbox_type.clone(),
            snapshot: cfg.snapshot.clone(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Sandbox {
    #[serde(alias = "sandboxId")]
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default, alias = "state")]
    pub(crate) status: String,
    #[serde(default)]
    pub(crate) labels: BTreeMap<String, String>,
}

impl Sandbox {
    pub(crate) fn is_ready(&self) -> bool {
        matches!(
            self.status.trim().to_ascii_lowercase().as_str(),
            "running" | "ready" | "idle"
        )
    }

    pub(crate) fn is_failed(&self) -> bool {
        matches!(
            self.status.trim().to_ascii_lowercase().as_str(),
            "failed" | "error" | "expired"
        )
    }

    pub(crate) fn is_stopped(&self) -> bool {
        matches!(
            self.status.trim().to_ascii_lowercase().as_str(),
            "stopped" | "archived"
        )
    }

    pub(crate) fn is_transitioning(&self) -> bool {
        matches!(
            self.status.trim().to_ascii_lowercase().as_str(),
            "stopping" | "deleting"
        )
    }

    pub(crate) fn is_gone(&self) -> bool {
        matches!(
            self.status.trim().to_ascii_lowercase().as_str(),
            "deleted" | "destroyed" | "terminated"
        )
    }

    /// Rejects unsafe path segments before interpolating an API-returned sandbox ID into URLs.
    pub(crate) fn ensure_safe_id(&self) -> Result<&str, DeployError> {
        let id = self.id.as_str();
        if id.is_empty()
            || id.len() > MAX_SANDBOX_ID_BYTES
            || id == "."
            || id == ".."
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err(DeployError::Unavailable);
        }
        Ok(id)
    }

    /// Fail-closed ownership check requiring canonical name and both Gatehouse labels.
    pub(crate) fn ensure_owned(&self, id: Uuid) -> Result<(), DeployError> {
        if self.name != Bootstrap::machine_name(id)
            || self.labels.get(LABEL_MANAGED_BY).map(String::as_str) != Some(LABEL_MANAGED_BY_VALUE)
            || self
                .labels
                .get(LABEL_COMPUTE_ID)
                .and_then(|value| value.parse::<Uuid>().ok())
                != Some(id)
        {
            return Err(DeployError::Conflict);
        }
        Ok(())
    }
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct PageInfo {
    #[serde(default, alias = "nextCursor", alias = "next_cursor")]
    pub(crate) next_cursor: Option<String>,
    #[serde(default, alias = "hasMore", alias = "has_more")]
    pub(crate) has_more: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SandboxListResponse {
    #[serde(default, alias = "items", alias = "data")]
    pub(crate) sandboxes: Vec<Sandbox>,
    #[serde(default, alias = "pageInfo", alias = "page_info")]
    pub(crate) page_info: Option<PageInfo>,
    #[serde(default, alias = "nextCursor", alias = "next_cursor")]
    pub(crate) next_cursor: Option<String>,
}

impl SandboxListResponse {
    /// Returns the next pagination cursor, stopping immediately when `hasMore == Some(false)`.
    pub(crate) fn next_cursor(&self) -> Option<&str> {
        if self.page_info.as_ref().and_then(|info| info.has_more) == Some(false) {
            return None;
        }
        self.page_info
            .as_ref()
            .and_then(|info| info.next_cursor.as_deref())
            .or(self.next_cursor.as_deref())
            .map(str::trim)
            .filter(|cursor| !cursor.is_empty())
    }
}

#[derive(Serialize)]
pub(crate) struct RunCommandRequest {
    #[serde(serialize_with = "serialize_zeroizing_str")]
    pub(crate) command: Zeroizing<String>,
    pub(crate) detached: bool,
}

impl RunCommandRequest {
    pub(crate) fn new(command: Zeroizing<String>, detached: bool) -> Self {
        Self { command, detached }
    }
}

impl fmt::Debug for RunCommandRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunCommandRequest")
            .field("command", &"<redacted>")
            .field("detached", &self.detached)
            .finish()
    }
}

fn serialize_zeroizing_str<S>(value: &Zeroizing<String>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    serializer.serialize_str(value.as_str())
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct RunCommandResponse {
    #[serde(default, alias = "exitCode")]
    pub(crate) exit_code: Option<i32>,
    #[serde(default)]
    pub(crate) status: Option<String>,
}

impl RunCommandResponse {
    /// Verifies a detached command did not immediately report a non-zero exit code or failure state.
    pub(crate) fn is_detached_ok(&self) -> bool {
        self.exit_code.is_none_or(|code| code == 0)
            && self.status.as_deref().is_none_or(|status| {
                !matches!(
                    status.trim().to_ascii_lowercase().as_str(),
                    "failed" | "error" | "errored"
                )
            })
    }
}
