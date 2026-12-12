use gatehouse_wire::{EnsureValid, FilesystemRequest, FilesystemResponse};

#[cfg(target_os = "linux")]
use super::authorize::{Assignment, RetainedAssignment};
use crate::CoreError;
use crate::manager::SessionManager;

impl SessionManager {
    /// Dispatch workspace access after checking the current owner and distinct file grant.
    pub async fn filesystem(
        &self,
        request: FilesystemRequest,
    ) -> Result<FilesystemResponse, CoreError> {
        request.ensure_valid()?;
        let session = match self.running_session(request.session_id).await {
            Ok(session) => session,
            Err(CoreError::SessionUnavailable) => {
                return self.retained_filesystem(request).await;
            }
            Err(error) => return Err(error),
        };
        if session.is_stopping() || session.is_stopped() || session.is_event_stream_failed() {
            return self.stopped_active_filesystem(&session, request).await;
        }
        self.policy
            .ensure_filesystem_authorized(&request, &session)?;
        #[cfg(target_os = "linux")]
        if let gatehouse_wire::FilesystemOperation::RestoreWorkspace { workspace } =
            &request.operation
        {
            return restore_workspace(&self.policy, &session, &request, workspace.clone()).await;
        }
        #[cfg(target_os = "linux")]
        if let gatehouse_wire::FilesystemOperation::StageAttachment {
            attachment_id,
            target_path,
            expected_size,
            expected_sha256,
        } = &request.operation
        {
            return crate::manager::attachments::stage_attachment(
                &session,
                self.session_attachments.as_ref(),
                &request,
                *attachment_id,
                target_path,
                *expected_size,
                expected_sha256,
            )
            .await;
        }
        if request.operation.is_git() {
            return crate::manager::git_operations::execute(&session, &request).await;
        }
        #[cfg(target_os = "linux")]
        {
            let filesystem = session
                .filesystem
                .0
                .as_ref()
                .ok_or(CoreError::SessionUnavailable)?
                .clone();
            let authorization = Assignment {
                policy: self.policy.clone(),
                session,
                is_stopped: false,
            };
            let span = tracing::Span::current();
            tokio::task::spawn_blocking(move || {
                let _entered = span.enter();
                filesystem.execute(&authorization, &request)
            })
            .await
            .map_err(|_| CoreError::SessionUnavailable)?
            .map_err(Into::into)
        }
        #[cfg(not(target_os = "linux"))]
        Err(orch_filesystem::FilesystemError::Unsupported.into())
    }

    async fn stopped_active_filesystem(
        &self,
        session: &std::sync::Arc<crate::session::ManagedSession>,
        request: FilesystemRequest,
    ) -> Result<FilesystemResponse, CoreError> {
        self.policy.ensure_retained_filesystem_authorized(
            &request,
            session.owner_id(),
            session.allowed_actions(),
        )?;
        #[cfg(target_os = "linux")]
        {
            let filesystem = session
                .filesystem
                .0
                .as_ref()
                .ok_or(CoreError::SessionUnavailable)?
                .as_stopped_read_only()?;
            let authorization = Assignment {
                policy: self.policy.clone(),
                session: session.clone(),
                is_stopped: true,
            };
            let span = tracing::Span::current();
            tokio::task::spawn_blocking(move || {
                let _entered = span.enter();
                filesystem.execute(&authorization, &request)
            })
            .await
            .map_err(|_| CoreError::SessionUnavailable)?
            .map_err(Into::into)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (session, request);
            Err(orch_filesystem::FilesystemError::Unsupported.into())
        }
    }

    async fn retained_filesystem(
        &self,
        request: FilesystemRequest,
    ) -> Result<FilesystemResponse, CoreError> {
        let retained = self
            .state
            .lock()
            .await
            .retained_filesystems
            .get(&request.session_id)
            .cloned()
            .ok_or(CoreError::SessionUnavailable)?;
        self.policy.ensure_retained_filesystem_authorized(
            &request,
            retained.owner_id,
            &retained.allowed_actions,
        )?;
        #[cfg(target_os = "linux")]
        {
            let session_id = request.session_id;
            let filesystem = retained.filesystem.clone();
            let authorization = RetainedAssignment {
                policy: self.policy.clone(),
                owner_id: retained.owner_id,
                allowed_actions: retained.allowed_actions,
            };
            let span = tracing::Span::current();
            let result = tokio::task::spawn_blocking(move || {
                let _entered = span.enter();
                let outcome = filesystem.execute(&authorization, &request);
                let is_gone = !filesystem.is_root_linked();
                (outcome, is_gone)
            })
            .await
            .map_err(|_| CoreError::SessionUnavailable)?;
            if result.1 {
                self.state
                    .lock()
                    .await
                    .retained_filesystems
                    .remove(&session_id);
            }
            result.0.map_err(Into::into)
        }
        #[cfg(not(target_os = "linux"))]
        Err(orch_filesystem::FilesystemError::Unsupported.into())
    }
}

#[cfg(target_os = "linux")]
async fn restore_workspace(
    policy: &crate::OrchestratorPolicy,
    session: &std::sync::Arc<crate::session::ManagedSession>,
    request: &FilesystemRequest,
    workspace: mochiba_checkpoint::PackedWorkspace,
) -> Result<FilesystemResponse, CoreError> {
    policy.ensure_filesystem_authorized(
        &request.with_operation(gatehouse_wire::FilesystemOperation::Capabilities),
        session,
    )?;
    let _commands = session.command_receipts.lock().await;
    if session
        .latest_turn
        .lock()
        .map_err(|_| CoreError::SessionUnavailable)?
        .is_some()
    {
        return Err(CoreError::Conflict("restore requires a fresh session"));
    }
    let fs = session
        .filesystem
        .0
        .clone()
        .ok_or(CoreError::SessionUnavailable)?;
    let rules = session
        .checkpoint_rules
        .clone()
        .ok_or(CoreError::Unauthorized("workspace transfer is unavailable"))?;
    tokio::task::spawn_blocking(move || fs.restore_checkpoint(&workspace, &rules))
        .await
        .map_err(|_| CoreError::SessionUnavailable)??;
    Ok(FilesystemResponse::RestoredWorkspace)
}
