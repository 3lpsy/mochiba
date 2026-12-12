use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use gatehouse_wire::{ApprovalDecision, ApprovalPolicy, HarnessKind, ProfileId, SessionAction};
use orch_runtime::BackendKind;

use crate::CoreError;

#[derive(Debug, Clone)]
pub struct OrchestratorPolicy {
    pub(crate) workspace_git_origins: Vec<String>,
    pub(crate) workspace_git_ca_pem: Option<Vec<u8>>,
    pub(crate) workspace_git_ssh_known_hosts: Option<String>,
    pub(crate) shared_storage_roots: BTreeMap<String, PathBuf>,
    pub(super) runtime: gatehouse_wire::RuntimeConstraints,
    pub(crate) allowed_workspace_roots: Vec<PathBuf>,
    pub(super) allowed_harnesses: BTreeSet<HarnessKind>,
    pub(super) allowed_profile_ids: BTreeSet<ProfileId>,
    pub(super) allowed_backends: BTreeSet<BackendKind>,
    pub(super) allowed_actions: BTreeSet<SessionAction>,
    pub(super) allowed_approval_policies: BTreeSet<ApprovalPolicy>,
    pub(super) allowed_approval_decisions: BTreeSet<ApprovalDecision>,
    pub(super) harness_limits: BTreeMap<HarnessKind, usize>,
    pub(super) allowed_local_uids: BTreeSet<u32>,
    pub(super) allowed_local_gids: BTreeSet<u32>,
    pub(super) allowed_images: BTreeSet<String>,
    pub(super) is_daemon_identity_allowed: bool,
    pub(super) is_root_allowed: bool,
    pub(super) max_sessions: usize,
}

#[must_use]
pub struct PolicyBuilder {
    policy: OrchestratorPolicy,
}

pub(crate) struct AuthorizedPaths {
    pub workspace: PathBuf,
    pub additional_directories: Vec<String>,
}

impl PolicyBuilder {
    pub fn new(workspace_roots: impl IntoIterator<Item = PathBuf>) -> Result<Self, CoreError> {
        let roots = workspace_roots
            .into_iter()
            .map(|root| canonicalize(&root))
            .collect::<Result<Vec<_>, _>>()?;
        if roots.is_empty() {
            return Err(CoreError::Unauthorized("no workspace roots are allowed"));
        }
        Ok(Self {
            policy: OrchestratorPolicy {
                workspace_git_origins: Vec::new(),
                workspace_git_ca_pem: None,
                workspace_git_ssh_known_hosts: None,
                shared_storage_roots: BTreeMap::new(),
                runtime: gatehouse_wire::RuntimeConstraints::default(),
                allowed_workspace_roots: roots,
                allowed_harnesses: HarnessKind::ALL.into_iter().collect(),
                allowed_profile_ids: BTreeSet::new(),
                allowed_backends: [BackendKind::Local].into_iter().collect(),
                allowed_actions: [
                    SessionAction::Start,
                    SessionAction::SendInput,
                    SessionAction::Observe,
                    SessionAction::RespondApproval,
                    SessionAction::Interrupt,
                    SessionAction::Terminate,
                ]
                .into_iter()
                .collect(),
                allowed_approval_policies: [ApprovalPolicy::Untrusted, ApprovalPolicy::OnRequest]
                    .into_iter()
                    .collect(),
                allowed_approval_decisions: [ApprovalDecision::AllowOnce, ApprovalDecision::Deny]
                    .into_iter()
                    .collect(),
                harness_limits: BTreeMap::new(),
                allowed_local_uids: BTreeSet::new(),
                allowed_local_gids: BTreeSet::new(),
                allowed_images: BTreeSet::new(),
                is_daemon_identity_allowed: true,
                is_root_allowed: false,
                max_sessions: 8,
            },
        })
    }

    pub fn workspace_git_origins(mut self, origins: &[String]) -> Result<Self, CoreError> {
        if origins.len() > 256 {
            return Err(CoreError::Unauthorized("too many Git origins"));
        }
        self.policy.workspace_git_origins = origins
            .iter()
            .map(|origin| {
                gatehouse_wire::workspace_git_origin(origin, true).map_err(CoreError::from)
            })
            .collect::<Result<_, _>>()?;
        Ok(self)
    }

    pub fn workspace_git_ca_file(mut self, path: &Path) -> Result<Self, CoreError> {
        self.policy.workspace_git_ca_pem = Some(orch_workspace_git::read_ca_pem_file(path)?);
        Ok(self)
    }

    pub fn workspace_git_ssh_known_hosts_file(mut self, path: &Path) -> Result<Self, CoreError> {
        self.policy.workspace_git_ssh_known_hosts =
            Some(orch_workspace_git::read_ssh_known_hosts_file(path)?);
        Ok(self)
    }

    pub fn shared_storage_roots(
        mut self,
        roots: &BTreeMap<String, PathBuf>,
    ) -> Result<Self, CoreError> {
        if roots.len() > 64 {
            return Err(CoreError::Unauthorized("too many shared storage roots"));
        }
        let mut resolved = BTreeMap::new();
        for (id, root) in roots {
            if id.is_empty()
                || id.len() > 128
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            {
                return Err(CoreError::Unauthorized("invalid shared storage ID"));
            }
            resolved.insert(id.clone(), canonicalize(root)?);
        }
        self.policy.shared_storage_roots = resolved;
        Ok(self)
    }
    pub fn runtime_constraints(mut self, constraints: gatehouse_wire::RuntimeConstraints) -> Self {
        self.policy.runtime = constraints;
        self
    }

    pub fn allowed_harnesses(mut self, harnesses: impl IntoIterator<Item = HarnessKind>) -> Self {
        self.policy.allowed_harnesses = harnesses.into_iter().collect();
        self
    }

    pub fn allowed_profiles(mut self, profiles: impl IntoIterator<Item = ProfileId>) -> Self {
        self.policy.allowed_profile_ids = profiles.into_iter().collect();
        self
    }

    pub fn allowed_backends(mut self, backends: impl IntoIterator<Item = BackendKind>) -> Self {
        self.policy.allowed_backends = backends.into_iter().collect();
        self
    }

    pub fn allowed_actions(mut self, actions: impl IntoIterator<Item = SessionAction>) -> Self {
        self.policy.allowed_actions = actions.into_iter().collect();
        self
    }

    pub fn allowed_approval_policies(
        mut self,
        policies: impl IntoIterator<Item = ApprovalPolicy>,
    ) -> Self {
        self.policy.allowed_approval_policies = policies.into_iter().collect();
        self
    }

    pub fn allowed_approval_decisions(
        mut self,
        decisions: impl IntoIterator<Item = ApprovalDecision>,
    ) -> Self {
        self.policy.allowed_approval_decisions = decisions.into_iter().collect();
        self
    }

    pub fn max_sessions(mut self, max_sessions: usize) -> Self {
        self.policy.max_sessions = max_sessions;
        self
    }

    pub fn harness_limit(mut self, harness: HarnessKind, limit: usize) -> Self {
        self.policy.harness_limits.insert(harness, limit);
        self
    }

    pub fn allowed_local_uids(mut self, uids: impl IntoIterator<Item = u32>) -> Self {
        self.policy.allowed_local_uids = uids.into_iter().collect();
        self
    }

    pub fn allowed_local_gids(mut self, gids: impl IntoIterator<Item = u32>) -> Self {
        self.policy.allowed_local_gids = gids.into_iter().collect();
        self
    }

    pub fn allowed_images(mut self, images: impl IntoIterator<Item = String>) -> Self {
        self.policy.allowed_images = images.into_iter().collect();
        self
    }

    pub fn daemon_identity(mut self, is_allowed: bool) -> Self {
        self.policy.is_daemon_identity_allowed = is_allowed;
        self
    }

    pub fn root_identity(mut self, is_allowed: bool) -> Self {
        self.policy.is_root_allowed = is_allowed;
        self
    }

    pub fn build(self) -> Result<OrchestratorPolicy, CoreError> {
        gatehouse_wire::EnsureValid::ensure_valid(&self.policy.runtime)?;
        if self.policy.allowed_profile_ids.is_empty() {
            return Err(CoreError::Unauthorized(
                "no orchestrator profiles are allowed",
            ));
        }
        if self.policy.max_sessions == 0 {
            return Err(CoreError::Unauthorized("maximum session count is zero"));
        }
        Ok(self.policy)
    }
}

pub(super) fn canonicalize(path: &Path) -> Result<PathBuf, CoreError> {
    fs::canonicalize(path).map_err(|error| CoreError::io("canonicalize workspace path", error))
}
