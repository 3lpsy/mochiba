use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use gatehouse_wire::RuntimeCapability;
use orch_runtime::{
    BackendKind, ExecutionBackend, HostIdentity, LaunchSpec, PersistedRuntimeIdentity,
    ProcessInspection, PtySession, PtySpec, RunningProcess, RuntimeError, RuntimeIdentity,
    RuntimeProcessId, RuntimeReconcileOutcome,
};

use super::model::KubernetesBackend;
use super::reconcile::reconcile_pod;
use crate::client::inspect_pod_status;
use crate::manifests::is_owned_pod;
use crate::process::KubernetesPtySession;
use crate::ws::{AttachAttempt, connect_exec_pty};

#[async_trait]
impl ExecutionBackend for KubernetesBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Kubernetes
    }

    fn capabilities(&self) -> BTreeSet<RuntimeCapability> {
        self.enforced_capabilities()
    }

    fn ensure_supported(&self, spec: &LaunchSpec) -> Result<(), RuntimeError> {
        self.ensure_launch_supported(spec)
    }

    async fn host_identity(
        &self,
        _identity: &RuntimeIdentity,
    ) -> Result<Option<HostIdentity>, RuntimeError> {
        Err(RuntimeError::Unsupported(
            "Kubernetes host identity mapping",
        ))
    }

    async fn spawn(&self, spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        self.spawn_pod(spec).await
    }

    async fn inspect(
        &self,
        process_id: &RuntimeProcessId,
    ) -> Result<ProcessInspection, RuntimeError> {
        let pod_name = self.parse_process_id(process_id)?;
        let expected_uid = self
            .tracked
            .lock()
            .await
            .get(process_id)
            .map(|tracked| tracked.pod_uid.clone());
        let Some(pod) = self.client.get_pod(pod_name).await? else {
            return Ok(ProcessInspection::Missing);
        };
        if !is_owned_pod(&pod.metadata.labels) {
            return Ok(ProcessInspection::Missing);
        }
        if let Some(uid) = expected_uid
            && pod.metadata.uid != uid
        {
            return Ok(ProcessInspection::Missing);
        }
        inspect_pod_status(&pod)
    }

    async fn destroy(&self, process_id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        async {
            let pod_name = self.parse_process_id(process_id)?;
            if let Some(ptys) = self.active_ptys.lock().await.remove(process_id) {
                for pty in ptys.into_iter().filter_map(|weak| weak.upgrade()) {
                    let _ = pty.close().await;
                }
            }
            let tracked = self.tracked.lock().await.get(process_id).cloned();
            if let Some(process) = tracked.as_ref().and_then(|entry| entry.process.upgrade()) {
                process.abort_streams();
            }
            let (pod_uid, secret_name, secret_uid, np_name, np_uid, ws_name, ws_uid) = match tracked
            {
                Some(entry) => (
                    Some(entry.pod_uid),
                    entry.secret_name,
                    entry.secret_uid,
                    entry.network_policy_name,
                    entry.network_policy_uid,
                    entry.workspace_secret_name,
                    entry.workspace_secret_uid,
                ),
                None => (
                    None,
                    Self::derived_secret_name(pod_name),
                    None,
                    Self::derived_network_policy_name(pod_name),
                    None,
                    Self::derived_workspace_secret_name(pod_name),
                    None,
                ),
            };
            self.cleanup_resources(
                pod_name,
                pod_uid.as_deref(),
                secret_name.as_deref(),
                secret_uid.as_deref(),
                np_name.as_deref(),
                np_uid.as_deref(),
                ws_name.as_deref(),
                ws_uid.as_deref(),
            )
            .await?;
            self.tracked.lock().await.remove(process_id);
            Ok(())
        }
        .await
    }

    async fn spawn_pty(&self, spec: PtySpec) -> Result<Arc<dyn PtySession>, RuntimeError> {
        if !self.config.is_exec_pty_enabled {
            return Err(RuntimeError::Unsupported("Kubernetes exec PTY"));
        }
        spec.ensure_valid()?;
        let pod_name = self.parse_process_id(&spec.process_id)?;
        let is_tracked = self.tracked.lock().await.contains_key(&spec.process_id);
        if !is_tracked {
            return Err(RuntimeError::Unsupported(
                "Kubernetes PTY requires an active tracked pod",
            ));
        }
        let command = spec
            .command
            .unwrap_or_else(|| vec!["/bin/sh".to_owned(), "-i".to_owned()]);
        let token = self.client.read_bearer_token().await?;
        let attempt = tokio::time::timeout(
            self.config.startup_timeout,
            connect_exec_pty(
                self.client.api_url(),
                self.client.tls_config(),
                self.client.namespace(),
                pod_name,
                &command,
                token.expose_secret(),
            ),
        )
        .await
        .map_err(|_| RuntimeError::Timeout("connect Kubernetes exec PTY"))??;
        let AttachAttempt::Connected(conn) = attempt else {
            return Err(RuntimeError::Unsupported("Kubernetes exec PTY"));
        };
        let session: Arc<dyn PtySession> =
            KubernetesPtySession::start(conn, spec.columns, spec.rows).await?;
        let mut active = self.active_ptys.lock().await;
        let entry = active.entry(spec.process_id).or_default();
        entry.retain(|weak| weak.strong_count() > 0);
        entry.push(Arc::downgrade(&session));
        Ok(session)
    }

    async fn reconcile_runtime(
        &self,
        process_id: &RuntimeProcessId,
        identity: &PersistedRuntimeIdentity,
    ) -> Result<RuntimeReconcileOutcome, RuntimeError> {
        reconcile_pod(self, process_id, identity).await
    }
}
