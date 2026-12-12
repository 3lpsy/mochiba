use super::{
    SessionManager,
    workspace_identity::GitIdentity,
    workspace_support::{BoundCredentials, git_reference},
};
use crate::CoreError;
use gatehouse_wire::{
    EnsureValid, ExecutionTarget, StartSessionEnvelope, WorkspaceBinding, WorkspaceGitSource,
};
use orch_runtime::StagedWorkspaceInput;
use orch_workspace_git::{
    AcquisitionPolicy, AcquisitionRequest, GitAcquirer, GitError, GitReference, Limits, Repository,
    Snapshot, TrustedOrigin, WorkspaceArtifactSource,
};
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

impl SessionManager {
    #[allow(clippy::too_many_lines)]
    pub(super) async fn prepare_git_workspace(
        &self,
        envelope: &StartSessionEnvelope,
        binding: &WorkspaceBinding,
        base: &Path,
        artifacts: Option<&dyn WorkspaceArtifactSource>,
        credentials: Option<&dyn orch_workspace_git::WorkspaceCredentialSource>,
    ) -> Result<(GitIdentity, Option<StagedWorkspaceInput>), CoreError> {
        let source = binding
            .git
            .as_ref()
            .ok_or(CoreError::Unauthorized("Git source is missing"))?;
        let cache = self.paths.root().join(".control/workspace-git");
        orch_filesystem::AssetRoot::new(&self.paths.root().join(".control"))?
            .directory("workspace-git", false)?
            .ensure_private()?;
        let limits = Limits::default();
        let snapshot=self.acquire_workspace_snapshot(binding,source,&cache,&limits,artifacts,credentials).await.map_err(|error|{
            tracing::warn!(workspace_id=%binding.workspace_id,placement_id=%binding.placement_id,stage="acquire",reason=%error,"workspace Git preparation failed");error
        })?;
        if let GitReference::Commit(expected) = git_reference(&source.reference)?
            && !expected.eq_ignore_ascii_case(&snapshot.manifest().commit)
        {
            return Err(GitError::SnapshotMismatch.into());
        }
        if source
            .expected_commit
            .as_ref()
            .is_some_and(|expected| !expected.eq_ignore_ascii_case(&snapshot.manifest().commit))
        {
            return Err(GitError::SnapshotMismatch.into());
        }
        let parent = base.join(".gatehouse-workspaces");
        orch_filesystem::AssetRoot::new(base)?
            .directory(".gatehouse-workspaces", false)?
            .ensure_private()?;
        let is_non_local = !envelope.request.execution.is_worker_identity();
        let placed = if !is_non_local
            && let Some(tree) = &source.worktree
        {
            let pool = self.paths.root().join(".control/git-worktrees");
            orch_filesystem::AssetRoot::new(&self.paths.root().join(".control"))?
                .directory("git-worktrees", false)?
                .ensure_private()?;
            orch_workspace_git::materialize_worktree(
                &snapshot,
                &parent,
                &binding.workspace_id,
                &pool,
                tree,
                &limits,
            )
            .await
        } else if is_non_local {
            orch_workspace_git::stage_snapshot(
                &snapshot,
                &parent,
                &binding.workspace_id,
                None,
                &limits,
            )
            .await
        } else {
            orch_workspace_git::materialize(
                &snapshot,
                &parent,
                &binding.workspace_id,
                None,
                &limits,
            )
            .await
        }
        .map_err(|error| {
            tracing::warn!(workspace_id=%binding.workspace_id,placement_id=%binding.placement_id,reason=%error,"workspace Git materialization failed");
            error
        })?;
        if placed.path != Path::new(&binding.path) {
            return Err(GitError::DestinationConflict.into());
        }
        let staged = match &envelope.request.execution {
            ExecutionTarget::Kubernetes { .. } => {
                let bundle_dir = cache.join("staged-bundles");
                let bundle_name = format!("{}.bundle", envelope.request.session_id);
                let bundle = orch_workspace_git::stage_bundle(
                    &snapshot,
                    &bundle_dir,
                    &bundle_name,
                    limits.max_bundle_bytes,
                    &limits,
                )?;
                Some(StagedWorkspaceInput::Bundle {
                    path: bundle.path,
                    sha256: bundle.sha256,
                    commit: bundle.commit,
                    canonical_url: bundle.canonical_url,
                })
            }
            ExecutionTarget::Docker { .. }
            | ExecutionTarget::Podman { .. }
            | ExecutionTarget::Libvirt { .. }
            | ExecutionTarget::Firecracker { .. }
            | ExecutionTarget::Bwrap => Some(StagedWorkspaceInput::Directory {
                host_path: placed.path.clone(),
            }),
            ExecutionTarget::Local { .. } | ExecutionTarget::Firemage => None,
        };
        Ok((
            GitIdentity {
                repository: source.repository.clone(),
                reference: source.reference.clone(),
                commit: placed.commit,
            },
            staged,
        ))
    }

    pub(super) async fn stage_reused_kubernetes_bundle(
        &self,
        envelope: &StartSessionEnvelope,
        checkout_dir: &Path,
        git: &GitIdentity,
    ) -> Result<StagedWorkspaceInput, CoreError> {
        let cache = self.paths.root().join(".control/workspace-git");
        orch_filesystem::AssetRoot::new(&self.paths.root().join(".control"))?
            .directory("workspace-git", false)?
            .ensure_private()?;
        let limits = Limits::default();
        let bundle_dir = cache.join("staged-bundles");
        let bundle_name = format!("{}.bundle", envelope.request.session_id);
        let bundle = orch_workspace_git::stage_bundle_from_checkout(
            checkout_dir,
            &git.repository,
            &bundle_dir,
            &bundle_name,
            limits.max_bundle_bytes,
            &limits,
        )
        .await?;
        Ok(StagedWorkspaceInput::Bundle {
            path: bundle.path,
            sha256: bundle.sha256,
            commit: bundle.commit,
            canonical_url: bundle.canonical_url,
        })
    }
    async fn acquire_workspace_snapshot(
        &self,
        binding: &WorkspaceBinding,
        source: &WorkspaceGitSource,
        cache: &Path,
        limits: &Limits,
        artifacts: Option<&dyn WorkspaceArtifactSource>,
        credentials: Option<&dyn orch_workspace_git::WorkspaceCredentialSource>,
    ) -> Result<Snapshot, CoreError> {
        let repository = Repository::parse(&source.repository)?;
        if let Some(artifact) = &source.artifact {
            artifact.ensure_valid()?;
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| CoreError::InvalidClock)?
                .as_secs();
            if artifact.workspace_id != binding.workspace_id
                || artifact.placement_id != binding.placement_id
                || artifact.generation != binding.generation
                || artifact.actor_id != binding.actor_id
                || artifact.profile_id != binding.profile_id
                || artifact.session_id != binding.session_id
                || artifact.conversation_id != binding.conversation_id
                || artifact.manifest.repository != repository.as_str()
                || artifact.expires_at_unix_seconds <= now
            {
                return Err(CoreError::Unauthorized("workspace artifact scope mismatch"));
            }
            return artifacts
                .ok_or(CoreError::Unauthorized(
                    "workspace artifact transport unavailable",
                ))?
                .download(artifact, cache, limits)
                .await
                .map_err(Into::into);
        }
        let acquirer = GitAcquirer::new(
            cache,
            AcquisitionPolicy {
                trusted_origins: self
                    .policy
                    .workspace_git_origins
                    .iter()
                    .map(|origin| TrustedOrigin {
                        origin: origin.clone(),
                        ca_pem: origin
                            .starts_with("https://")
                            .then(|| self.policy.workspace_git_ca_pem.clone())
                            .flatten(),
                        ssh_known_hosts: origin
                            .starts_with("ssh://")
                            .then(|| self.policy.workspace_git_ssh_known_hosts.clone())
                            .flatten(),
                    })
                    .collect(),
                limits: limits.clone(),
            },
        )?;
        acquirer
            .acquire(
                &AcquisitionRequest {
                    repository,
                    reference: source.expected_commit.as_ref().map_or_else(
                        || git_reference(&source.reference),
                        |commit| Ok(GitReference::Commit(commit.clone())),
                    )?,
                    ca_pem: source.ca_pem.as_deref().map(|pem| pem.as_bytes().to_vec()),
                    ssh_known_hosts: source.ssh_known_hosts.clone(),
                },
                &BoundCredentials {
                    binding,
                    source: credentials,
                },
            )
            .await
            .map_err(Into::into)
    }
}
