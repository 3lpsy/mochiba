use gatehouse_wire::{ActorId, CommandEnvelope, HarnessCommand, SessionAction};

use crate::CoreError;
use crate::policy::OrchestratorPolicy;
use crate::session::ManagedSession;

impl OrchestratorPolicy {
    pub(crate) fn ensure_filesystem_authorized(
        &self,
        request: &gatehouse_wire::FilesystemRequest,
        session: &ManagedSession,
    ) -> Result<(), CoreError> {
        if request.actor_id != session.owner_id() {
            return Err(CoreError::SessionUnavailable);
        }
        if request.operation.is_git() {
            self.ensure_terminal_authorized(request.actor_id, session)?;
        }
        let action = match request.operation.permission() {
            gatehouse_wire::FilesystemPermission::Read => SessionAction::BrowseFiles,
            gatehouse_wire::FilesystemPermission::Create => SessionAction::CreateFiles,
            gatehouse_wire::FilesystemPermission::Write => SessionAction::WriteFiles,
            gatehouse_wire::FilesystemPermission::Delete => SessionAction::DeleteFiles,
        };
        if !self.allowed_actions.contains(&action) || !session.is_action_allowed(action) {
            return Err(CoreError::Unauthorized(
                "filesystem action is outside the grant",
            ));
        }
        Ok(())
    }

    pub(crate) fn ensure_retained_filesystem_authorized(
        &self,
        request: &gatehouse_wire::FilesystemRequest,
        owner_id: ActorId,
        allowed_actions: &std::collections::BTreeSet<SessionAction>,
    ) -> Result<(), CoreError> {
        if request.actor_id != owner_id {
            return Err(CoreError::SessionUnavailable);
        }
        if !self.allowed_actions.contains(&SessionAction::BrowseFiles)
            || !allowed_actions.contains(&SessionAction::BrowseFiles)
        {
            return Err(CoreError::Unauthorized(
                "filesystem action is outside the grant",
            ));
        }
        if !request.operation.is_read_only_browse() {
            return Err(CoreError::Filesystem(
                orch_filesystem::FilesystemError::Unsupported,
            ));
        }
        Ok(())
    }

    pub(crate) fn authorize_command(
        &self,
        envelope: &CommandEnvelope,
        session: &ManagedSession,
    ) -> Result<(), CoreError> {
        if envelope.actor_id != session.owner_id() {
            return Err(CoreError::SessionUnavailable);
        }
        let action = envelope.command.action();
        if !self.allowed_actions.contains(&action) || !session.is_action_allowed(action) {
            return Err(CoreError::Unauthorized(
                "session action is outside the grant",
            ));
        }
        if let HarnessCommand::RespondApproval { decision, .. }
        | HarnessCommand::RespondNetworkPrompt { decision, .. } = &envelope.command
            && !self.allowed_approval_decisions.contains(decision)
        {
            return Err(CoreError::Unauthorized(
                "approval decision is outside the profile",
            ));
        }
        Ok(())
    }

    pub(crate) fn authorize_observe(
        &self,
        actor_id: ActorId,
        session: &ManagedSession,
    ) -> Result<(), CoreError> {
        if actor_id != session.owner_id() {
            return Err(CoreError::SessionUnavailable);
        }
        if !self.allowed_actions.contains(&SessionAction::Observe)
            || !session.is_action_allowed(SessionAction::Observe)
        {
            return Err(CoreError::Unauthorized("observe is outside the grant"));
        }
        Ok(())
    }

    pub(crate) fn ensure_terminal_authorized(
        &self,
        actor: ActorId,
        session: &ManagedSession,
    ) -> Result<(), CoreError> {
        if actor != session.owner_id()
            || !self.allowed_actions.contains(&SessionAction::Terminal)
            || !session.is_action_allowed(SessionAction::Terminal)
        {
            return Err(CoreError::Unauthorized(
                "terminal requires session owner grant",
            ));
        }
        Ok(())
    }
}
