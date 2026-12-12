use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use deployer::{Backend, Bootstrap, DeployError};
use uuid::Uuid;

use crate::auth::{DockerAuthStage, ensure_private_auth_file};
use crate::cli::{
    InspectedContainer, build_inspect_args, build_list_managed_args, build_pull_args,
    build_remove_args, build_run_args, build_token_exec_args, is_matching_managed_labels,
    is_missing_container, is_name_conflict, parse_container_id, parse_inspected_container,
    parse_managed_list,
};
use crate::config::{ContainerDeployConfig, ContainerEngine, ensure_valid_endpoint};
use crate::runner::{ContainerCommandRunner, SystemContainerCommandRunner};
use crate::seed::{
    SeedPayloads, SeedRollbackGuard, ensure_state_dir, list_seed_dir_leases, remove_lease_dirs,
    stage_seed_dir,
};

const QUICK_TIMEOUT: Duration = Duration::from_secs(30);
const SLOW_TIMEOUT: Duration = Duration::from_secs(120);

/// Single-host Docker or Podman `Backend` for ephemeral Gatehouse orchestrators.
pub struct ContainerDeployer {
    engine: ContainerEngine,
    config: ContainerDeployConfig,
    runner: Arc<dyn ContainerCommandRunner>,
}

impl ContainerDeployer {
    pub fn new(
        engine: ContainerEngine,
        config: ContainerDeployConfig,
    ) -> Result<Self, DeployError> {
        config.validate()?;
        Ok(Self {
            engine,
            config,
            runner: Arc::new(SystemContainerCommandRunner),
        })
    }

    #[must_use]
    pub fn with_runner(mut self, runner: Arc<dyn ContainerCommandRunner>) -> Self {
        self.runner = runner;
        self
    }

    async fn pull_with_auth(&self, id: Uuid) -> Result<(), DeployError> {
        let Some(auth_file) = self.config.registry_auth_file.clone() else {
            return Ok(());
        };
        let binary = self.config.effective_binary(self.engine);
        match self.engine {
            ContainerEngine::Podman => {
                let verify_path = auth_file.clone();
                tokio::task::spawn_blocking(move || {
                    ensure_private_auth_file(&verify_path).map(|_| ())
                })
                .await
                .map_err(|_| DeployError::Unavailable)??;
                let args = build_pull_args(self.engine, &self.config.image, &auth_file);
                let out = self.runner.run(binary, &args, None, SLOW_TIMEOUT).await?;
                if out.is_success {
                    Ok(())
                } else {
                    Err(DeployError::Unavailable)
                }
            }
            ContainerEngine::Docker => {
                let state_dir = self.config.state_dir.clone();
                let auth_stage = tokio::task::spawn_blocking(move || {
                    DockerAuthStage::stage(&state_dir, id, &auth_file)
                })
                .await
                .map_err(|_| DeployError::Unavailable)??;
                let args = build_pull_args(self.engine, &self.config.image, auth_stage.path());
                let pull_res = self.runner.run(binary, &args, None, SLOW_TIMEOUT).await;
                let cleanup_res = tokio::task::spawn_blocking(move || auth_stage.cleanup())
                    .await
                    .map_err(|_| DeployError::Unavailable)?;
                let out = pull_res?;
                cleanup_res?;
                if out.is_success {
                    Ok(())
                } else {
                    Err(DeployError::Unavailable)
                }
            }
        }
    }

    async fn inspect_container(
        &self,
        name: &str,
    ) -> Result<Option<InspectedContainer>, DeployError> {
        let binary = self.config.effective_binary(self.engine);
        let args = build_inspect_args(name);
        let out = self.runner.run(binary, &args, None, QUICK_TIMEOUT).await?;
        if out.is_success {
            parse_inspected_container(&out.stdout).map(Some)
        } else if is_missing_container(&out.stderr) {
            Ok(None)
        } else {
            Err(DeployError::Unavailable)
        }
    }

    async fn remove_lease_dirs_async(&self, id: Uuid) -> Result<(), DeployError> {
        let state_dir = self.config.state_dir.clone();
        tokio::task::spawn_blocking(move || remove_lease_dirs(&state_dir, id))
            .await
            .map_err(|_| DeployError::Unavailable)?
    }

    async fn rollback_failed_run(&self, id: Uuid, is_name_conflict: bool) -> DeployError {
        let mut is_conflict = is_name_conflict;
        // Never touch a pre-existing container when `run` failed due to a name collision.
        if !is_conflict {
            let name = Bootstrap::machine_name(id);
            if let Ok(Some(inspected)) = self.inspect_container(&name).await {
                if is_matching_managed_labels(&inspected.labels, id, self.engine) {
                    let binary = self.config.effective_binary(self.engine);
                    let rm_args = build_remove_args(&inspected.id);
                    let _ = self.runner.run(binary, &rm_args, None, QUICK_TIMEOUT).await;
                } else {
                    is_conflict = true;
                }
            }
        }
        let _ = self.remove_lease_dirs_async(id).await;
        if is_conflict {
            DeployError::Conflict
        } else {
            DeployError::Unavailable
        }
    }
}

#[async_trait]
impl Backend for ContainerDeployer {
    async fn provision(&self, id: Uuid, bootstrap: &Bootstrap) -> Result<(), DeployError> {
        self.config.validate()?;
        bootstrap.ensure_zero_secret()?;
        ensure_valid_endpoint(&bootstrap.endpoint)?;

        let state_dir = self.config.state_dir.clone();
        let payloads = SeedPayloads::from(bootstrap);
        let seed_dir =
            tokio::task::spawn_blocking(move || stage_seed_dir(&state_dir, id, &payloads))
                .await
                .map_err(|_| DeployError::Unavailable)??;
        let mut seed_guard = SeedRollbackGuard::new(self.config.state_dir.clone(), id);

        if let Err(err) = self.pull_with_auth(id).await {
            let _ = self.remove_lease_dirs_async(id).await;
            seed_guard.disarm();
            return Err(err);
        }

        let binary = self.config.effective_binary(self.engine);
        let run_args = build_run_args(self.engine, &self.config, id, bootstrap, &seed_dir);
        let run_res = self.runner.run(binary, &run_args, None, SLOW_TIMEOUT).await;
        let run_out = match run_res {
            Ok(out) if out.is_success => out,
            other => {
                let conflict = matches!(&other, Ok(out) if is_name_conflict(&out.stderr));
                let err = self.rollback_failed_run(id, conflict).await;
                seed_guard.disarm();
                return Err(err);
            }
        };

        let Ok(container_id) = parse_container_id(&run_out.stdout) else {
            let err = self.rollback_failed_run(id, false).await;
            seed_guard.disarm();
            return Err(err);
        };

        let exec_args = build_token_exec_args(&container_id);
        let exec_res = self
            .runner
            .run(
                binary,
                &exec_args,
                Some(bootstrap.token.as_bytes()),
                QUICK_TIMEOUT,
            )
            .await;
        if !matches!(exec_res, Ok(ref out) if out.is_success) {
            let rm_args = build_remove_args(&container_id);
            let _ = self.runner.run(binary, &rm_args, None, QUICK_TIMEOUT).await;
            let _ = self.remove_lease_dirs_async(id).await;
            seed_guard.disarm();
            return Err(DeployError::Unavailable);
        }

        seed_guard.disarm();
        Ok(())
    }

    async fn destroy(&self, id: Uuid) -> Result<(), DeployError> {
        let state_dir = self.config.state_dir.clone();
        tokio::task::spawn_blocking(move || ensure_state_dir(&state_dir))
            .await
            .map_err(|_| DeployError::Unavailable)??;

        let name = Bootstrap::machine_name(id);
        if let Some(inspected) = self.inspect_container(&name).await? {
            if !is_matching_managed_labels(&inspected.labels, id, self.engine) {
                return Err(DeployError::Conflict);
            }
            let binary = self.config.effective_binary(self.engine);
            let rm_args = build_remove_args(&inspected.id);
            let out = self
                .runner
                .run(binary, &rm_args, None, QUICK_TIMEOUT)
                .await?;
            if !out.is_success && !is_missing_container(&out.stderr) {
                return Err(DeployError::Unavailable);
            }
        }

        self.remove_lease_dirs_async(id).await
    }

    async fn list_managed(&self) -> Result<Vec<Uuid>, DeployError> {
        let state_dir = self.config.state_dir.clone();
        let dir_ids = tokio::task::spawn_blocking(move || list_seed_dir_leases(&state_dir))
            .await
            .map_err(|_| DeployError::Unavailable)??;

        let binary = self.config.effective_binary(self.engine);
        let args = build_list_managed_args(self.engine);
        let out = self.runner.run(binary, &args, None, QUICK_TIMEOUT).await?;
        if !out.is_success {
            return Err(DeployError::Unavailable);
        }
        let container_ids = parse_managed_list(self.engine, &out.stdout)?;
        let merged: BTreeSet<Uuid> = dir_ids.union(&container_ids).copied().collect();
        Ok(merged.into_iter().collect())
    }
}
