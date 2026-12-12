use crate::RelayError;
use gatehouse_wire::{ActorId, EnsureValid, ProfileId, RequestId, ServiceProtocol, SessionId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayEgress {
    Orchestrator,
    Gatehouse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RelayPurpose {
    WorkspaceArtifact {
        artifact_id: String,
        sha256: String,
        workspace_revision: u64,
    },
    WorkspaceService {
        service_id: String,
        service_revision: u64,
    },
    RuntimeService {
        session_id: SessionId,
        service_id: String,
        service_revision: u64,
        policy_id: String,
        policy_revision: u64,
    },
    SessionPreview {
        session_id: SessionId,
        port: u16,
        protocol: ServiceProtocol,
    },
}

impl RelayPurpose {
    pub(crate) fn session_id(&self) -> Option<SessionId> {
        match self {
            Self::RuntimeService { session_id, .. } | Self::SessionPreview { session_id, .. } => {
                Some(*session_id)
            }
            Self::WorkspaceArtifact { .. } | Self::WorkspaceService { .. } => None,
        }
    }
}

/// Construct the expected scope from authenticated catalog/assignment state, never client assertions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayScope {
    pub actor_id: ActorId,
    pub profile_id: ProfileId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement_id: Option<String>,
    pub orchestrator_id: String,
    pub connection_id: RequestId,
    pub route_id: String,
    pub route_revision: u64,
    pub egress: RelayEgress,
    pub purpose: RelayPurpose,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayLimits {
    pub max_bytes: u64,
    pub idle_timeout_ms: u32,
    pub write_timeout_ms: u32,
    pub max_connections: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayGrant {
    pub id: RequestId,
    pub scope: RelayScope,
    pub expires_at_unix_ms: u64,
    pub limits: RelayLimits,
}

impl RelayGrant {
    pub(crate) fn ensure_valid(&self, now: u64) -> Result<u64, RelayError> {
        self.id
            .ensure_valid()
            .map_err(|_| RelayError::Invalid("grant ID"))?;
        self.scope.ensure_valid()?;
        let ttl = self
            .expires_at_unix_ms
            .checked_sub(now)
            .filter(|ttl| *ttl > 0 && *ttl <= 3_600_000)
            .ok_or(RelayError::Expired)?;
        if self.limits.max_bytes == 0
            || self.limits.max_bytes > 128 * 1024 * 1024 * 1024
            || !(10..=300_000).contains(&self.limits.idle_timeout_ms)
            || !(10..=300_000).contains(&self.limits.write_timeout_ms)
            || !(1..=16).contains(&self.limits.max_connections)
        {
            return Err(RelayError::Invalid("relay limits"));
        }
        Ok(ttl)
    }
}
impl RelayScope {
    fn ensure_valid(&self) -> Result<(), RelayError> {
        self.actor_id
            .ensure_valid()
            .map_err(|_| RelayError::Invalid("actor"))?;
        self.profile_id
            .ensure_valid()
            .map_err(|_| RelayError::Invalid("profile"))?;
        self.connection_id
            .ensure_valid()
            .map_err(|_| RelayError::Invalid("connection"))?;
        if let Some(workspace_id) = &self.workspace_id {
            identifier(workspace_id)?;
        }
        if let Some(placement_id) = &self.placement_id {
            identifier(placement_id)?;
        }
        for value in [&self.orchestrator_id, &self.route_id] {
            identifier(value)?;
        }
        revision(self.route_revision)?;
        match &self.purpose {
            RelayPurpose::WorkspaceArtifact {
                artifact_id,
                sha256,
                workspace_revision,
            } => {
                if self.workspace_id.is_none() || self.placement_id.is_none() {
                    return Err(RelayError::Invalid("workspace scope"));
                }
                identifier(artifact_id)?;
                revision(*workspace_revision)?;
                if sha256.len() != 64
                    || !sha256
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                {
                    return Err(RelayError::Invalid("artifact digest"));
                }
            }
            RelayPurpose::WorkspaceService {
                service_id,
                service_revision,
            } => {
                if self.workspace_id.is_none() || self.placement_id.is_none() {
                    return Err(RelayError::Invalid("workspace scope"));
                }
                identifier(service_id)?;
                revision(*service_revision)?;
            }
            RelayPurpose::RuntimeService {
                session_id,
                service_id,
                service_revision,
                policy_id,
                policy_revision,
            } => {
                session_id
                    .ensure_valid()
                    .map_err(|_| RelayError::Invalid("session"))?;
                identifier(service_id)?;
                revision(*service_revision)?;
                identifier(policy_id)?;
                revision(*policy_revision)?;
            }
            RelayPurpose::SessionPreview {
                session_id,
                port,
                protocol,
            } => {
                session_id
                    .ensure_valid()
                    .map_err(|_| RelayError::Invalid("session"))?;
                if *port < gatehouse_wire::MIN_PREVIEW_PORT {
                    return Err(RelayError::Invalid("preview port"));
                }
                if !matches!(protocol, ServiceProtocol::Http | ServiceProtocol::Tcp) {
                    return Err(RelayError::Invalid("preview protocol"));
                }
            }
        }
        Ok(())
    }
}
fn identifier(value: &str) -> Result<(), RelayError> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        return Err(RelayError::Invalid("identifier"));
    }
    Ok(())
}
fn revision(value: u64) -> Result<(), RelayError> {
    if value == 0 {
        return Err(RelayError::Invalid("revision"));
    }
    Ok(())
}
