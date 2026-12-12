use crate::{
    BoatDeployConfig, bootstrap,
    client::BoatClient,
    wire::{CreateSandboxRequest, RunCommandRequest, Sandbox},
};
use async_trait::async_trait;
use deployer::{Backend, Bootstrap, DeployError};
use std::collections::{BTreeSet, HashSet};
use tokio::time::{Duration, Instant};
use uuid::Uuid;
use zeroize::Zeroizing;

const LIST_PAGE_LIMIT: &str = "100";
const MAX_LIST_PAGES: usize = 50;

#[async_trait]
impl Backend for BoatDeployConfig {
    async fn provision(&self, id: Uuid, bootstrap: &Bootstrap) -> Result<(), DeployError> {
        BoatClient::connect(self)
            .await?
            .provision(self, id, bootstrap)
            .await
    }

    async fn destroy(&self, id: Uuid) -> Result<(), DeployError> {
        BoatClient::connect(self).await?.destroy(id).await
    }

    async fn list_managed(&self) -> Result<Vec<Uuid>, DeployError> {
        BoatClient::connect(self).await?.list_managed().await
    }
}

impl BoatClient {
    pub(crate) async fn provision(
        &self,
        cfg: &BoatDeployConfig,
        id: Uuid,
        bootstrap: &Bootstrap,
    ) -> Result<(), DeployError> {
        bootstrap.ensure_zero_secret()?;
        let enroll_cmd = bootstrap::enroll_command(cfg, id, bootstrap)?;
        let daemon_cmd = bootstrap::daemon_command(cfg)?;

        let create_req = CreateSandboxRequest::new(cfg, id);
        let idempotency_key = Bootstrap::machine_name(id);
        let created = self.create_sandbox(&create_req, &idempotency_key).await?;
        created.ensure_owned(id)?;
        let sandbox_id = created.ensure_safe_id()?.to_owned();

        let outcome = self
            .wait_and_bootstrap(
                &sandbox_id,
                &created,
                self.ready_timeout,
                enroll_cmd,
                daemon_cmd,
            )
            .await;
        if let Err(err) = outcome {
            tracing::warn!(
                compute_id = %id,
                sandbox_id = %sandbox_id,
                "boat.dev sandbox provisioning failed; rolling back sandbox"
            );
            self.rollback_sandbox(&sandbox_id).await;
            return Err(err);
        }
        Ok(())
    }

    async fn wait_and_bootstrap(
        &self,
        sandbox_id: &str,
        created: &Sandbox,
        ready_budget: Duration,
        enroll_cmd: Zeroizing<String>,
        daemon_cmd: Zeroizing<String>,
    ) -> Result<(), DeployError> {
        if created.is_failed() || created.is_gone() {
            return Err(DeployError::Unavailable);
        }
        if !created.is_ready() {
            self.wait_until_ready(sandbox_id, ready_budget).await?;
        }

        let enroll_req = RunCommandRequest::new(enroll_cmd, false);
        let enroll_resp = self.run_command(sandbox_id, &enroll_req).await?;
        if enroll_resp.exit_code != Some(0) {
            return Err(DeployError::Unavailable);
        }

        let daemon_req = RunCommandRequest::new(daemon_cmd, true);
        let daemon_resp = self.run_command(sandbox_id, &daemon_req).await?;
        if !daemon_resp.is_detached_ok() {
            return Err(DeployError::Unavailable);
        }
        Ok(())
    }

    async fn wait_until_ready(
        &self,
        sandbox_id: &str,
        budget: Duration,
    ) -> Result<(), DeployError> {
        let deadline = Instant::now() + budget;
        let mut delay = self.poll_initial_backoff;
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or(DeployError::Unavailable)?;
            if remaining.is_zero() {
                return Err(DeployError::Unavailable);
            }
            if tokio::time::timeout(remaining, tokio::time::sleep(delay))
                .await
                .is_err()
            {
                return Err(DeployError::Unavailable);
            }

            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or(DeployError::Unavailable)?;
            if remaining.is_zero() {
                return Err(DeployError::Unavailable);
            }
            let sandbox = tokio::time::timeout(remaining, self.get_sandbox(sandbox_id))
                .await
                .map_err(|_| DeployError::Unavailable)??
                .ok_or(DeployError::Unavailable)?;

            if sandbox.is_ready() {
                return Ok(());
            }
            if sandbox.is_failed() || sandbox.is_gone() {
                return Err(DeployError::Unavailable);
            }
            delay = delay.saturating_mul(2).min(self.poll_max_backoff);
        }
    }

    async fn rollback_sandbox(&self, sandbox_id: &str) {
        let stop_budget = self.rollback_timeout / 2;
        let delete_budget = self.rollback_timeout.saturating_sub(stop_budget);
        match tokio::time::timeout(stop_budget, self.stop_sandbox(sandbox_id)).await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                tracing::warn!(
                    sandbox_id,
                    ?err,
                    "boat.dev rollback stop failed; continuing to delete"
                );
            }
            Err(_) => {
                tracing::warn!(
                    sandbox_id,
                    "boat.dev rollback stop timed out; continuing to delete"
                );
            }
        }
        match tokio::time::timeout(delete_budget, self.delete_sandbox(sandbox_id)).await {
            Ok(Ok(_)) => {}
            Ok(Err(err)) => tracing::warn!(sandbox_id, ?err, "boat.dev rollback delete failed"),
            Err(_) => tracing::warn!(sandbox_id, "boat.dev rollback delete timed out"),
        }
    }

    pub(crate) async fn destroy(&self, id: Uuid) -> Result<(), DeployError> {
        let target_name = Bootstrap::machine_name(id);
        let sandboxes = self.list_all_sandboxes().await?;
        let mut verified = Vec::new();
        for sandbox in sandboxes {
            if sandbox.name != target_name || sandbox.is_gone() {
                continue;
            }
            let Some(authoritative) = self.resolve_authoritative(sandbox).await? else {
                continue;
            };
            authoritative.ensure_owned(id)?;
            let sandbox_id = authoritative.ensure_safe_id()?.to_owned();
            verified.push((sandbox_id, authoritative));
        }
        if verified.iter().any(|(_, sb)| sb.is_transitioning()) {
            return Err(DeployError::Unavailable);
        }

        for (sandbox_id, sandbox) in verified {
            if !sandbox.is_stopped() {
                self.stop_sandbox(&sandbox_id).await?;
            }
            let needs_confirm = self.delete_sandbox(&sandbox_id).await?;
            if needs_confirm
                && let Some(still_present) = self.get_sandbox(&sandbox_id).await?
                && !still_present.is_gone()
            {
                return Err(DeployError::Unavailable);
            }
        }
        Ok(())
    }

    pub(crate) async fn list_managed(&self) -> Result<Vec<Uuid>, DeployError> {
        let sandboxes = self.list_all_sandboxes().await?;
        let mut ids = BTreeSet::new();
        for sandbox in sandboxes {
            if sandbox.is_gone() {
                continue;
            }
            let Some(id) = Bootstrap::parse_machine_name(&sandbox.name) else {
                continue;
            };
            let Some(authoritative) = self.resolve_authoritative(sandbox).await? else {
                continue;
            };
            if authoritative.ensure_owned(id).is_ok() {
                ids.insert(id);
            }
        }
        Ok(ids.into_iter().collect())
    }

    async fn resolve_authoritative(
        &self,
        sandbox: Sandbox,
    ) -> Result<Option<Sandbox>, DeployError> {
        if !sandbox.labels.is_empty() {
            return Ok(Some(sandbox));
        }
        let sandbox_id = sandbox.ensure_safe_id()?;
        Ok(self
            .get_sandbox(sandbox_id)
            .await?
            .filter(|full| !full.is_gone()))
    }

    async fn list_all_sandboxes(&self) -> Result<Vec<Sandbox>, DeployError> {
        let mut all = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen_cursors = HashSet::new();
        for _ in 0..MAX_LIST_PAGES {
            let page = self
                .list_sandboxes_page(LIST_PAGE_LIMIT, cursor.as_deref())
                .await?;
            let next = page.next_cursor().map(str::to_owned);
            all.extend(page.sandboxes);
            let Some(next) = next else {
                return Ok(all);
            };
            if !seen_cursors.insert(next.clone()) {
                return Err(DeployError::Unavailable);
            }
            cursor = Some(next);
        }
        Err(DeployError::Unavailable)
    }
}
