use super::SessionManager;
use crate::CoreError;
use gatehouse_wire::{ActorId, SessionAction, SessionId};

impl SessionManager {
    pub async fn editor_close(&self, actor: ActorId, id: SessionId) -> Result<(), CoreError> {
        let session = self.running_session(id).await?;
        if session.owner_id() != actor {
            return Err(CoreError::Unauthorized("editor owner required"));
        }
        let mut editor = session.editor.lock().await;
        if let Some(process) = editor.as_mut() {
            process
                .close()
                .await
                .map_err(|e| CoreError::io("close editor", e))?;
            editor.take();
        }
        Ok(())
    }
    pub async fn editor_connect(
        &self,
        actor: ActorId,
        id: SessionId,
    ) -> Result<tokio::net::UnixStream, CoreError> {
        let session = self.running_session(id).await?;
        self.policy.ensure_terminal_authorized(actor, &session)?;
        if session.is_stopping()
            || ![SessionAction::BrowseFiles, SessionAction::WriteFiles]
                .into_iter()
                .all(|action| session.is_action_allowed(action))
        {
            return Err(CoreError::Unauthorized(
                "workspace editor requires file and terminal grants",
            ));
        }
        let identity = session.terminal_context.ensure_identity()?;
        let mut editor = session.editor.lock().await;
        if session.is_stopping() {
            return Err(CoreError::SessionUnavailable);
        }
        if let Some(current) = editor.as_mut() {
            if current
                .is_running()
                .map_err(|e| CoreError::io("inspect editor", e))?
            {
                return current
                    .connect()
                    .await
                    .map_err(|e| CoreError::io("connect editor", e));
            }
            editor.take();
        }
        let mut process =
            orch_editor::Editor::launch(&session.terminal_context.workspace, &identity)
                .await
                .map_err(|e| CoreError::io("start editor", e))?;
        let stream = process
            .connect()
            .await
            .map_err(|e| CoreError::io("connect editor", e))?;
        *editor = Some(process);
        Ok(stream)
    }
}
