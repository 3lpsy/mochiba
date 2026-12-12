use crate::{
    ActorId, EnsureValid, ProfileId, SessionId, ValidationErrors, validation::ValidationBuilder,
};
use serde::{Deserialize, Serialize};

/// Trusted control assignment; browser start requests cannot supply a placement binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceBinding {
    pub workspace_id: String,
    pub placement_id: String,
    pub generation: u64,
    pub actor_id: ActorId,
    pub profile_id: ProfileId,
    pub session_id: SessionId,
    pub conversation_id: SessionId,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_id: Option<String>,
    #[serde(default)]
    pub git: Option<Box<crate::WorkspaceGitSource>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_rules: Option<mochiba_checkpoint::CaptureRules>,
    pub is_managed: bool,
    pub is_create: bool,
}
impl EnsureValid for WorkspaceBinding {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        if let Some(rules) = &self.checkpoint_rules {
            v.require(
                self.is_managed && rules.is_valid(),
                "checkpoint_rules",
                "invalid",
                "checkpoints require bounded rules on a managed placement",
            );
        }
        if let Some(storage_id) = &self.storage_id {
            v.require(
                self.is_managed
                    && !storage_id.is_empty()
                    && storage_id.len() <= 128
                    && storage_id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
                "storage_id",
                "invalid",
                "shared storage requires a managed placement and an ASCII identifier",
            );
        }
        if let Some(git) = &self.git {
            v.merge(git.ensure_valid(), "git");
            v.require(
                self.is_managed,
                "git",
                "invalid",
                "Git requires a managed placement",
            );
        }
        for (field, value) in [
            ("workspace_id", &self.workspace_id),
            ("placement_id", &self.placement_id),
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
            self.generation > 0,
            "generation",
            "invalid",
            "must be positive",
        );
        v.merge(self.actor_id.ensure_valid(), "actor_id");
        v.merge(self.profile_id.ensure_valid(), "profile_id");
        v.merge(self.session_id.ensure_valid(), "session_id");
        v.merge(self.conversation_id.ensure_valid(), "conversation_id");
        v.require(
            self.path.starts_with('/')
                && self.path.len() <= 4096
                && !self.path.contains(['\\', '\0'])
                && !self.path.contains("//")
                && !self.path.chars().any(char::is_control)
                && self.path.split('/').all(|c| c != "." && c != ".."),
            "path",
            "invalid",
            "requires a clean absolute path",
        );
        v.finish()
    }
}
