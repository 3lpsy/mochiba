use std::sync::Arc;

use gatehouse_wire::{ActorId, AuthRefreshMetadata, ExecutionTarget, SessionId, SessionIdentity};
use orch_runtime::RuntimeIdentity;
use orch_secrets::{AuthRefresher, SecretError, StagedAuthSnapshot};

use super::state::SessionManager;
use crate::{CoreError, session::ManagedSession};

pub(crate) struct AuthRefreshState {
    pub staged: Arc<std::sync::Mutex<Option<StagedAuthSnapshot>>>,
    pub refresher: Option<Arc<dyn AuthRefresher>>,
}

impl SessionManager {
    /// Inspect a running session's isolated native auth file and persist any validated refresh.
    pub async fn sync_session_auth(
        &self,
        actor_id: ActorId,
        session_id: SessionId,
    ) -> Result<bool, CoreError> {
        let session = self.running_session(session_id).await?;
        self.policy.authorize_observe(actor_id, &session)?;
        Ok(self.sync_refreshed_auth(&session).await)
    }

    pub(super) async fn sync_refreshed_auth(&self, session: &ManagedSession) -> bool {
        if matches!(
            session.terminal_context.execution,
            ExecutionTarget::Kubernetes { .. }
        ) {
            return false;
        }
        let state = session.auth_refresh.lock().await;
        let Some(state) = state.as_ref() else {
            return false;
        };
        let Some(refresher) = state.refresher.as_ref() else {
            return false;
        };
        let snapshot = match state.staged.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => return false,
        };
        let Some(snapshot) = snapshot else {
            return false;
        };
        let home = session.home.clone();
        let identity = runtime_identity(&session.terminal_context.execution);
        let harness = snapshot.harness;
        let initial_digest = snapshot.initial_digest;
        let read = tokio::task::spawn_blocking(move || {
            orch_runtime::read_refreshed_auth_file(&home, &identity, harness, &initial_digest)
        })
        .await;
        let updated_auth = match read {
            Ok(Ok(Some(auth))) => auth,
            Ok(Ok(None)) => return false,
            Ok(Err(_)) | Err(_) => {
                tracing::warn!(
                    session_id = %session.session_id(),
                    reason = "invalid_refreshed_auth_file",
                    "ignored invalid or unsafe refreshed native auth file"
                );
                return false;
            }
        };
        let new_digest = orch_runtime::auth_file_digest(&updated_auth.content);
        let metadata = AuthRefreshMetadata {
            session_id: session.session_id(),
            credential_id: snapshot.credential_id.clone(),
            expected_version: snapshot.expected_version,
            harness: snapshot.harness,
        };
        match refresher
            .refresh_auth(&metadata, &updated_auth.content)
            .await
        {
            Ok(new_version) => {
                if let Ok(mut guard) = state.staged.lock() {
                    *guard = Some(StagedAuthSnapshot {
                        expected_version: new_version,
                        initial_digest: new_digest,
                        ..snapshot
                    });
                }
                tracing::info!(
                    session_id = %session.session_id(),
                    credential_id = %metadata.credential_id,
                    version = new_version,
                    "persisted refreshed native subscription auth"
                );
                true
            }
            Err(SecretError::Conflict) => {
                if let Ok(mut guard) = state.staged.lock() {
                    *guard = None;
                }
                tracing::warn!(
                    session_id = %session.session_id(),
                    reason = "auth_refresh_conflict",
                    "skipped stale native auth refresh writeback"
                );
                false
            }
            Err(_) => {
                tracing::warn!(
                    session_id = %session.session_id(),
                    reason = "auth_refresh_failed",
                    "native auth refresh writeback failed"
                );
                false
            }
        }
    }
}

fn runtime_identity(execution: &ExecutionTarget) -> RuntimeIdentity {
    match execution {
        ExecutionTarget::Firemage
        | ExecutionTarget::Bwrap
        | ExecutionTarget::Libvirt { .. }
        | ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        } => RuntimeIdentity::Current,
        ExecutionTarget::Local {
            identity:
                SessionIdentity::Unix {
                    uid,
                    gid,
                    supplementary_groups,
                },
        } => RuntimeIdentity::Unix {
            uid: *uid,
            gid: *gid,
            supplementary_groups: supplementary_groups.clone(),
        },
        ExecutionTarget::Docker { uid, gid, .. }
        | ExecutionTarget::Podman { uid, gid, .. }
        | ExecutionTarget::Kubernetes { uid, gid, .. }
        | ExecutionTarget::Firecracker { uid, gid, .. } => RuntimeIdentity::Unix {
            uid: *uid,
            gid: *gid,
            supplementary_groups: Vec::new(),
        },
    }
}
