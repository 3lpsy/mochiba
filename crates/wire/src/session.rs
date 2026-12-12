use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::validation::ValidationBuilder;
use crate::{
    ActorId, CommandId, EnsureValid, HarnessCommand, HarnessEvent, HarnessKind, HarnessOptions,
    MAX_ASSET_COLLECTION_BYTES, ProfileId, ResolvedAsset, SessionAction, SessionId,
    ValidationErrors,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionIdentity {
    Daemon,
    Unix {
        uid: u32,
        gid: u32,
        #[serde(default)]
        supplementary_groups: Vec<u32>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExecutionTarget {
    Local {
        identity: SessionIdentity,
    },
    Firemage,
    Firecracker {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
        uid: u32,
        gid: u32,
    },
    Docker {
        image: String,
        uid: u32,
        gid: u32,
    },
    Podman {
        image: String,
        uid: u32,
        gid: u32,
    },
    Kubernetes {
        image: String,
        uid: u32,
        gid: u32,
    },
    Libvirt {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
        uid: u32,
        gid: u32,
    },
    Bwrap,
}

impl ExecutionTarget {
    pub const GRANT_NAMES: [&'static str; 8] = [
        "local",
        "docker",
        "podman",
        "firemage",
        "kubernetes",
        "libvirt",
        "firecracker",
        "bwrap",
    ];

    pub const fn grant_name(&self) -> &'static str {
        match self {
            Self::Local { .. } => "local",
            Self::Docker { .. } => "docker",
            Self::Podman { .. } => "podman",
            Self::Firemage => "firemage",
            Self::Kubernetes { .. } => "kubernetes",
            Self::Libvirt { .. } => "libvirt",
            Self::Firecracker { .. } => "firecracker",
            Self::Bwrap => "bwrap",
        }
    }

    pub fn is_worker_identity(&self) -> bool {
        matches!(
            self,
            Self::Firemage
                | Self::Local {
                    identity: SessionIdentity::Daemon
                }
        )
    }
    pub fn is_guest_or_local_process(&self) -> bool {
        matches!(self, Self::Firemage | Self::Local { .. })
    }

    pub fn is_staged_git_workspace_supported(&self) -> bool {
        matches!(
            self,
            Self::Local { .. }
                | Self::Firemage
                | Self::Docker { .. }
                | Self::Podman { .. }
                | Self::Kubernetes { .. }
                | Self::Libvirt { .. }
                | Self::Firecracker { .. }
                | Self::Bwrap
        )
    }
}

impl EnsureValid for ExecutionTarget {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        match self {
            Self::Local {
                identity:
                    SessionIdentity::Unix {
                        supplementary_groups,
                        ..
                    },
            } => {
                validation.require(
                    supplementary_groups.len() <= 64,
                    "identity.supplementary_groups",
                    "too_many",
                    "must contain at most 64 groups",
                );
                validation.require(
                    supplementary_groups.iter().collect::<BTreeSet<_>>().len()
                        == supplementary_groups.len(),
                    "identity.supplementary_groups",
                    "duplicate",
                    "must not contain duplicate groups",
                );
            }
            Self::Docker { image, .. }
            | Self::Podman { image, .. }
            | Self::Firecracker {
                image: Some(image), ..
            } => {
                validation.text(image, "image", 512);
                validation.require(
                    orch_image_ref::ensure_digest_pinned(image).is_ok(),
                    "image",
                    "unpinned_image",
                    "must be pinned with an sha256 digest",
                );
            }
            Self::Kubernetes { image, uid, gid } => {
                validation.text(image, "image", 512);
                validation.require(
                    orch_image_ref::ensure_digest_pinned(image).is_ok(),
                    "image",
                    "unpinned_image",
                    "must be pinned with an sha256 digest",
                );
                validation.require(
                    *uid > 0 && *gid > 0,
                    "identity",
                    "root_disallowed",
                    "Kubernetes pods require a non-root UID and GID",
                );
            }
            Self::Libvirt { image, .. } => {
                if let Some(image) = image {
                    validation.text(image, "image", 512);
                    validation.require(
                        orch_image_ref::ensure_digest_pinned(image).is_ok(),
                        "image",
                        "unpinned_image",
                        "must be pinned with an sha256 digest",
                    );
                }
            }
            Self::Local { .. }
            | Self::Firemage
            | Self::Firecracker { image: None, .. }
            | Self::Bwrap => {}
        }
        validation.finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartSessionRequest {
    pub session_id: SessionId,
    pub owner_id: ActorId,
    pub profile_id: ProfileId,
    pub harness: HarnessKind,
    pub workspace: String,
    pub execution: ExecutionTarget,
    #[serde(default)]
    pub options: HarnessOptions,
    #[serde(default)]
    pub assets: Vec<ResolvedAsset>,
    #[serde(default)]
    pub allowed_actions: BTreeSet<SessionAction>,
}

impl EnsureValid for StartSessionRequest {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.merge(self.session_id.ensure_valid(), "session_id");
        validation.merge(self.owner_id.ensure_valid(), "owner_id");
        validation.merge(self.profile_id.ensure_valid(), "profile_id");
        validation.text(&self.workspace, "workspace", 4_096);
        validation.require(
            self.assets.len() <= 1_000,
            "assets",
            "too_many",
            "must contain at most 1000 assets",
        );
        let total_asset_bytes = self.assets.iter().try_fold(0_usize, |total, asset| {
            total.checked_add(asset.content.len())
        });
        validation.require(
            total_asset_bytes.is_some_and(|total| total <= MAX_ASSET_COLLECTION_BYTES),
            "assets",
            "too_large",
            "asset collection exceeds the maximum encoded size",
        );
        validation.require(
            self.allowed_actions.contains(&SessionAction::Start),
            "allowed_actions",
            "missing_action",
            "must allow session start",
        );
        validation.merge(self.execution.ensure_valid(), "execution");
        validation.merge(self.options.ensure_valid(), "options");
        validation.require(
            (self.harness == HarnessKind::Acp) == self.options.acp_agent_id.is_some(),
            "options.acp_agent_id",
            "harness_mismatch",
            "acp_agent_id must be set if and only if harness is acp",
        );
        for (index, asset) in self.assets.iter().enumerate() {
            validation.merge(asset.ensure_valid(), &format!("assets[{index}]"));
        }
        validation.finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartSessionEnvelope {
    pub actor_id: ActorId,
    pub request: StartSessionRequest,
    pub idempotency_key: CommandId,
}

impl EnsureValid for StartSessionEnvelope {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.merge(self.actor_id.ensure_valid(), "actor_id");
        validation.merge(self.idempotency_key.ensure_valid(), "idempotency_key");
        validation.require(
            self.actor_id == self.request.owner_id,
            "actor_id",
            "owner_mismatch",
            "must match the session owner",
        );
        validation.merge(self.request.ensure_valid(), "request");
        validation.finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandEnvelope {
    pub command_id: CommandId,
    pub session_id: SessionId,
    pub actor_id: ActorId,
    pub command: HarnessCommand,
}

impl EnsureValid for CommandEnvelope {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.merge(self.command_id.ensure_valid(), "command_id");
        validation.merge(self.session_id.ensure_valid(), "session_id");
        validation.merge(self.actor_id.ensure_valid(), "actor_id");
        validation.merge(self.command.ensure_valid(), "command");
        validation.finish()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub session_id: SessionId,
    pub sequence: u64,
    pub emitted_at_unix_ms: u64,
    pub event: HarnessEvent,
}

impl EnsureValid for EventEnvelope {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.merge(self.session_id.ensure_valid(), "session_id");
        validation.require(
            self.sequence > 0,
            "sequence",
            "out_of_range",
            "must be greater than zero",
        );
        validation.require(
            self.emitted_at_unix_ms > 0,
            "emitted_at_unix_ms",
            "out_of_range",
            "must be greater than zero",
        );
        validation.merge(self.event.ensure_valid(), "event");
        validation.finish()
    }
}
