use crate::forget::KIND_WRITE_RECEIPTS;
use gatehouse_wire::{
    FilesystemOperation, FilesystemPermission, FilesystemRequest, RequestId, SessionAction,
};
use mochiba_state::{
    Gatehouse, Machine, Principal, Profile, ServerError, SessionRecord,
    service::{change, digest, now},
};
use mochiba_workspaces::WorkspaceBindings as _;
use orch_control::{
    FilesystemFailure, FilesystemOutcome, ServerMessage, ensure_filesystem_request,
};
use serde::{Deserialize, Serialize};
use std::future::Future;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilesystemRecord {
    pub request: FilesystemRequest,
    pub machine_id: String,
    pub runtime_epoch: Option<RequestId>,
    pub sequence: u64,
    pub outcome: Option<FilesystemOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at_unix_seconds: Option<u64>,
}

pub trait FilesystemRequests {
    fn request_filesystem(
        &self,
        actor: &Principal,
        request: FilesystemRequest,
    ) -> impl Future<Output = Result<FilesystemRecord, ServerError>> + Send;
    fn filesystem_result(
        &self,
        actor: &Principal,
        session_id: &str,
        request_id: &str,
    ) -> impl Future<Output = Result<FilesystemRecord, ServerError>> + Send;
}

impl FilesystemRequests for Gatehouse {
    async fn request_filesystem(
        &self,
        actor: &Principal,
        request: FilesystemRequest,
    ) -> Result<FilesystemRecord, ServerError> {
        ensure_filesystem_request(&request).map_err(|_| ServerError::Invalid)?;
        let _guard = self.mutation.lock().await;
        let session = ensure_filesystem_access(self, actor, &request).await?;
        let request_key = request.request_id.to_string();
        if let Some(document) = self.store.get("filesystem_requests", &request_key).await? {
            let record: FilesystemRecord =
                serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
            if matches!(request.operation, FilesystemOperation::WriteChunk { .. })
                && let Some(receipt) = self.store.get(KIND_WRITE_RECEIPTS, &request_key).await?
            {
                let hash = digest(&serde_json::to_vec(&request).map_err(|_| ServerError::Invalid)?);
                if receipt.value.as_str() != Some(&hash) {
                    return Err(ServerError::Conflict);
                }
                return filesystem_outcome(self, record).await;
            }
            if record.request != request {
                return Err(ServerError::Conflict);
            }
            return filesystem_outcome(self, record).await;
        }
        if session.status == "reconciliation_required" {
            return Err(ServerError::RuntimeUnavailable);
        }
        if session.status == "preparing" {
            return Err(ServerError::Unavailable);
        }
        let is_stopped = is_stopped_or_ended(self, &session).await?;
        if is_stopped && !request.operation.is_read_only_browse() {
            return Err(ServerError::RuntimeUnavailable);
        }
        let (doc, mut machine): (_, Machine) =
            self.document("machines", &session.machine_id).await?;
        let is_machine_unavailable = machine.is_revoked
            || machine.is_draining
            || machine.expires_at <= now()
            || machine.last_heartbeat.saturating_add(60) < now();
        if is_stopped {
            let is_connected = machine.connection_id.is_some()
                && self.connections.lock().await.get(&machine.id) == machine.connection_id.as_ref();
            if is_machine_unavailable
                || !is_connected
                || session.started_runtime_epoch.is_none()
                || machine.runtime_epoch != session.started_runtime_epoch
            {
                return Err(ServerError::RuntimeUnavailable);
            }
        } else if is_machine_unavailable {
            return Err(ServerError::Unavailable);
        }
        machine.next_assignment = machine
            .next_assignment
            .checked_add(1)
            .ok_or(ServerError::Conflict)?;
        let record = FilesystemRecord {
            request: request.clone(),
            machine_id: machine.id.clone(),
            runtime_epoch: machine.runtime_epoch,
            sequence: machine.next_assignment,
            outcome: None,
            completed_at_unix_seconds: None,
        };
        let assignment = ServerMessage::Filesystem {
            sequence: record.sequence,
            expires_at_unix_seconds: now() + 300,
            request,
            traceparent: gatehouse_trace_context::traceparent(),
        };
        self.store
            .apply(vec![
                change("machines", &machine.id, Some(doc.revision), &machine)?,
                change(
                    "assignments",
                    &format!("{}-{:020}", machine.id, record.sequence),
                    None,
                    &assignment,
                )?,
                change("filesystem_requests", &request_key, None, &record)?,
            ])
            .await?;
        self.changed.notify_waiters();
        Ok(record)
    }

    async fn filesystem_result(
        &self,
        actor: &Principal,
        session_id: &str,
        request_id: &str,
    ) -> Result<FilesystemRecord, ServerError> {
        let (_, record): (_, FilesystemRecord) =
            self.document("filesystem_requests", request_id).await?;
        if record.request.session_id.to_string() != session_id {
            return Err(ServerError::Forbidden);
        }
        ensure_filesystem_access(self, actor, &record.request).await?;
        filesystem_outcome(self, record).await
    }
}

async fn filesystem_outcome(
    server: &Gatehouse,
    mut record: FilesystemRecord,
) -> Result<FilesystemRecord, ServerError> {
    if record.outcome.is_none() {
        let (_, machine): (_, Machine) = server.document("machines", &record.machine_id).await?;
        if machine.runtime_epoch != record.runtime_epoch
            || machine.is_revoked
            || machine.is_draining
        {
            record.outcome = Some(FilesystemOutcome::Failed {
                reason: FilesystemFailure::Indeterminate,
            });
        }
    }
    Ok(record)
}

async fn ensure_filesystem_access(
    server: &Gatehouse,
    actor: &Principal,
    request: &FilesystemRequest,
) -> Result<SessionRecord, ServerError> {
    if actor.actor_id != request.actor_id {
        return Err(ServerError::Forbidden);
    }
    let (_, session): (_, SessionRecord) = server
        .document("sessions", &request.session_id.to_string())
        .await?;
    let (_, profile): (_, Profile) = server
        .document("profiles", &session.start.request.profile_id.to_string())
        .await?;
    let action = match request.operation.permission() {
        FilesystemPermission::Read => SessionAction::BrowseFiles,
        FilesystemPermission::Create => SessionAction::CreateFiles,
        FilesystemPermission::Write => SessionAction::WriteFiles,
        FilesystemPermission::Delete => SessionAction::DeleteFiles,
    };
    if request.operation.is_git()
        && (!profile.allowed_actions.contains(&SessionAction::Terminal)
            || !session
                .start
                .request
                .allowed_actions
                .contains(&SessionAction::Terminal))
    {
        return Err(ServerError::Forbidden);
    }
    if session.owner_id != actor.actor_id
        || !actor.is_profile_allowed(profile.id)
        || !actor.is_target_allowed(&session.start.request.execution)
        || !profile.enabled
        || !profile.allowed_actions.contains(&action)
        || !session.start.request.allowed_actions.contains(&action)
    {
        return Err(ServerError::Forbidden);
    }
    if is_stopped_or_ended(server, &session).await? {
        server
            .ensure_session_workspace_access(actor, &session)
            .await?;
    } else {
        server
            .ensure_session_workspace_runtime_access(actor, &session)
            .await?;
    }
    Ok(session)
}

async fn is_stopped_or_ended(
    server: &Gatehouse,
    session: &SessionRecord,
) -> Result<bool, ServerError> {
    if is_stopped_status(&session.status) {
        return Ok(true);
    }
    server.is_session_ending(session.id).await
}

fn is_stopped_status(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "stopped")
}
