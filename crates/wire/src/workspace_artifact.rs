use crate::{
    ActorId, EnsureValid, ProfileId, RequestId, SessionId, ValidationErrors,
    validation::ValidationBuilder,
};
use serde::{Deserialize, Serialize};

pub const WORKSPACE_ARTIFACT_CHUNK_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceGitManifest {
    pub repository: String,
    pub commit: String,
    pub sha256: String,
    pub bundle_bytes: u64,
    pub file_count: usize,
    pub checkout_bytes: u64,
}

/// Issued by the authenticated controller, never accepted from browser start payloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceGitArtifact {
    pub artifact_id: RequestId,
    pub manifest: WorkspaceGitManifest,
    pub workspace_id: String,
    pub workspace_revision: u64,
    pub profile_id: ProfileId,
    pub actor_id: ActorId,
    pub session_id: SessionId,
    pub conversation_id: SessionId,
    pub placement_id: String,
    pub generation: u64,
    pub orchestrator_id: String,
    pub connection_id: RequestId,
    pub expires_at_unix_seconds: u64,
}
impl EnsureValid for WorkspaceGitArtifact {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        v.merge(self.artifact_id.ensure_valid(), "artifact_id");
        v.merge(self.profile_id.ensure_valid(), "profile_id");
        v.merge(self.actor_id.ensure_valid(), "actor_id");
        v.merge(self.session_id.ensure_valid(), "session_id");
        v.merge(self.conversation_id.ensure_valid(), "conversation_id");
        v.merge(self.connection_id.ensure_valid(), "connection_id");
        for (field, value) in [
            ("workspace_id", &self.workspace_id),
            ("placement_id", &self.placement_id),
            ("orchestrator_id", &self.orchestrator_id),
        ] {
            v.require(
                !value.is_empty()
                    && value.len() <= 128
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
                field,
                "invalid",
                "requires an ASCII identifier",
            );
        }
        v.require(
            self.workspace_revision > 0 && self.generation > 0 && self.expires_at_unix_seconds > 0,
            "scope",
            "invalid",
            "positive revision, generation and expiry required",
        );
        let m = &self.manifest;
        v.require(
            crate::workspace_git_origin(&m.repository, false).is_ok(),
            "repository",
            "invalid",
            "requires HTTPS repository",
        );
        for (field, value, length) in [("commit", &m.commit, 40), ("sha256", &m.sha256, 64)] {
            v.require(
                value.len() == length
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                field,
                "invalid",
                "requires a lowercase hex digest",
            );
        }
        v.require(
            m.bundle_bytes > 0
                && m.bundle_bytes <= 64 * 1024 * 1024
                && m.checkout_bytes <= 256 * 1024 * 1024
                && m.file_count <= 50_000,
            "manifest",
            "invalid",
            "artifact exceeds transfer bounds",
        );
        v.finish()
    }
}
