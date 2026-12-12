//! Filesystem authorizer adapters for running and retained stopped sessions.

use gatehouse_wire::FilesystemRequest;

use crate::CoreError;

pub(super) struct Assignment {
    pub policy: crate::OrchestratorPolicy,
    pub session: std::sync::Arc<crate::session::ManagedSession>,
    pub is_stopped: bool,
}

impl orch_filesystem::FilesystemAuthorizer for Assignment {
    fn ensure_authorized(
        &self,
        request: &FilesystemRequest,
    ) -> Result<(), orch_filesystem::FilesystemError> {
        if self.is_stopped {
            return self
                .policy
                .ensure_retained_filesystem_authorized(
                    request,
                    self.session.owner_id(),
                    self.session.allowed_actions(),
                )
                .map_err(map_auth_error);
        }
        if self.session.is_stopping()
            || self.session.is_stopped()
            || self.session.is_event_stream_failed()
        {
            return Err(orch_filesystem::FilesystemError::Unauthorized);
        }
        self.policy
            .ensure_filesystem_authorized(request, &self.session)
            .map_err(|_| orch_filesystem::FilesystemError::Unauthorized)
    }
}

pub(super) struct RetainedAssignment {
    pub policy: crate::OrchestratorPolicy,
    pub owner_id: gatehouse_wire::ActorId,
    pub allowed_actions: std::collections::BTreeSet<gatehouse_wire::SessionAction>,
}

impl orch_filesystem::FilesystemAuthorizer for RetainedAssignment {
    fn ensure_authorized(
        &self,
        request: &FilesystemRequest,
    ) -> Result<(), orch_filesystem::FilesystemError> {
        self.policy
            .ensure_retained_filesystem_authorized(request, self.owner_id, &self.allowed_actions)
            .map_err(map_auth_error)
    }
}

fn map_auth_error(error: CoreError) -> orch_filesystem::FilesystemError {
    match error {
        CoreError::Filesystem(error) => error,
        _ => orch_filesystem::FilesystemError::Unauthorized,
    }
}
