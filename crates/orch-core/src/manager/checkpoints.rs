use super::SessionManager;
use gatehouse_wire::{ActorId, SessionId, TurnId};

impl SessionManager {
    pub async fn capture_workspace_checkpoint(
        &self,
        actor: ActorId,
        session: SessionId,
        turn: Option<TurnId>,
    ) -> Option<mochiba_checkpoint::PackedWorkspace> {
        #[cfg(target_os = "linux")]
        {
            let session = self.running_session(session).await.ok()?;
            self.policy.authorize_observe(actor, &session).ok()?;
            let rules = session.checkpoint_rules.clone()?;
            self.policy
                .ensure_filesystem_authorized(
                    &gatehouse_wire::FilesystemRequest {
                        request_id: gatehouse_wire::RequestId::new(),
                        actor_id: actor,
                        session_id: session.session_id(),
                        root_id: "workspace".into(),
                        path: String::new(),
                        operation: gatehouse_wire::FilesystemOperation::Capabilities,
                    },
                    &session,
                )
                .ok()?;
            let fs = session.filesystem.0.clone()?;
            let _commands = session.command_receipts.lock().await;
            if *session.latest_turn.lock().ok()? != turn {
                return None;
            }
            tokio::task::spawn_blocking(move || fs.capture_checkpoint(&rules))
                .await
                .ok()?
                .ok()
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (self, actor, session, turn);
            None
        }
    }
}
