use crate::WorkspaceAdmissionService as _;
use gatehouse_store::Change;
use gatehouse_wire::{SessionId, WorkspaceBinding};
use mochiba_session_links::SessionLineage as _;
use mochiba_state::{Gatehouse, Principal, Profile, ServerError, SessionRecord, service::change};
use std::future::Future;

pub trait WorkspaceBindings {
    fn workspace_session_binding(
        &self,
        id: SessionId,
    ) -> impl Future<Output = Result<Option<WorkspaceBinding>, ServerError>> + Send;
    fn ensure_session_workspace_access(
        &self,
        actor: &Principal,
        session: &SessionRecord,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn ensure_session_workspace_runtime_access(
        &self,
        actor: &Principal,
        session: &SessionRecord,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn is_session_ending(
        &self,
        session: SessionId,
    ) -> impl Future<Output = Result<bool, ServerError>> + Send;
}

impl WorkspaceBindings for Gatehouse {
    async fn workspace_session_binding(
        &self,
        id: SessionId,
    ) -> Result<Option<WorkspaceBinding>, ServerError> {
        self.store
            .get("session_workspaces", &id.to_string())
            .await?
            .map(|row| serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable))
            .transpose()
    }
    async fn ensure_session_workspace_access(
        &self,
        actor: &Principal,
        session: &SessionRecord,
    ) -> Result<(), ServerError> {
        if let Some(binding) = self.workspace_session_binding(session.id).await? {
            let (_, profile): (_, Profile) = self
                .document("profiles", &binding.profile_id.to_string())
                .await?;
            self.ensure_workspace_use(actor, &binding.workspace_id, &profile)
                .await?;
        }
        Ok(())
    }
    async fn ensure_session_workspace_runtime_access(
        &self,
        actor: &Principal,
        session: &SessionRecord,
    ) -> Result<(), ServerError> {
        self.ensure_session_workspace_access(actor, session).await?;
        self.ensure_session_not_ending(session.id).await?;
        if let Some(binding) = self.workspace_session_binding(session.id).await? {
            ensure_workspace_writer(self, &binding).await?;
        }
        Ok(())
    }
    async fn is_session_ending(&self, session: SessionId) -> Result<bool, ServerError> {
        match self.ensure_session_not_ending(session).await {
            Ok(()) => Ok(false),
            Err(ServerError::Conflict) => Ok(true),
            Err(error) => Err(error),
        }
    }
}
pub(super) async fn ensure_workspace_writer(
    server: &Gatehouse,
    binding: &WorkspaceBinding,
) -> Result<(), ServerError> {
    let (_, writer): (_, SessionId) = server
        .document("workspace_writers", &binding.workspace_id)
        .await?;
    if writer != binding.conversation_id {
        return Err(ServerError::Conflict);
    }
    Ok(())
}

pub(super) async fn reserve_workspace_writer(
    server: &Gatehouse,
    workspace: &str,
    session: SessionId,
) -> Result<Vec<Change>, ServerError> {
    let current = server.store.get("workspace_writers", workspace).await?;
    if let Some(row) = &current {
        let owner: SessionId =
            serde_json::from_value(row.value.clone()).map_err(|_| ServerError::Unavailable)?;
        if owner == session {
            return Ok(vec![]);
        }
        let mut after = None;
        loop {
            let page = server
                .store
                .list_page("session_workspaces", after.as_deref(), 100)
                .await?;
            for row in page.documents {
                let binding: WorkspaceBinding =
                    serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
                if binding.workspace_id != workspace || binding.conversation_id != owner {
                    continue;
                }
                let (_, record): (_, SessionRecord) = server
                    .document("sessions", &binding.session_id.to_string())
                    .await?;
                if server
                    .store
                    .get("session_releases", &record.id.to_string())
                    .await?
                    .is_none()
                {
                    return Err(ServerError::Conflict);
                }
            }
            after = page.next;
            if after.is_none() {
                break;
            }
        }
    }
    Ok(vec![change(
        "workspace_writers",
        workspace,
        current.map(|row| row.revision),
        &session,
    )?])
}
