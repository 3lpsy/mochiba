use gatehouse_wire::{ActorId, ExecutionTarget, SessionId};

use super::SessionManager;
use crate::{CoreError, session::ManagedSession};

impl SessionManager {
    pub async fn set_session_suspended(
        &self,
        actor: ActorId,
        session_id: SessionId,
        is_suspended: bool,
    ) -> Result<(), CoreError> {
        let session = self.running_session(session_id).await?;
        self.policy.authorize_observe(actor, &session)?;
        if !matches!(
            session.terminal_context.execution,
            ExecutionTarget::Local { .. } | ExecutionTarget::Firemage
        ) {
            return Err(CoreError::Conflict(
                "session suspension is only supported for local processes",
            ));
        }
        let _commands = session.command_receipts.lock().await;
        if session.is_stopping() || session.is_event_stream_failed() {
            return Err(CoreError::SessionUnavailable);
        }
        if *session.suspended.borrow() == is_suspended {
            return Ok(());
        }
        if is_suspended {
            session.suspended.send_replace(true);
            if let Err(error) = session.driver.suspend().await {
                session.suspended.send_replace(false);
                return Err(error.into());
            }
        } else {
            session.driver.resume().await?;
            session.suspended.send_replace(false);
        }
        Ok(())
    }

    pub(super) async fn ensure_continuation(
        &self,
        envelope: &gatehouse_wire::StartSessionEnvelope,
        parent: Option<SessionId>,
        workspace: &std::path::Path,
    ) -> Result<(), CoreError> {
        let Some(parent) = parent else {
            return Ok(());
        };
        let parent = self.running_session(parent).await?;
        if parent.owner_id() != envelope.actor_id
            || parent.profile_id != envelope.request.profile_id
            || !*parent.suspended.borrow()
            || parent.terminal_context.workspace != workspace
            || parent.terminal_context.execution != envelope.request.execution
        {
            return Err(CoreError::Unauthorized(
                "continuation must reuse its suspended parent's profile and workspace",
            ));
        }
        Ok(())
    }

    pub(super) async fn materialize_session_assets(
        envelope: &gatehouse_wire::StartSessionEnvelope,
        remote_assets: Option<super::SessionRemoteAssets>,
        home: &std::path::Path,
        workspace: &std::path::Path,
        is_continuation: bool,
    ) -> Result<orch_assets::MaterializedAssets, CoreError> {
        let has_remote = remote_assets
            .as_ref()
            .is_some_and(|remote| !remote.assets.is_empty());
        if matches!(
            envelope.request.execution,
            ExecutionTarget::Kubernetes { .. }
        ) && (!envelope.request.assets.is_empty() || has_remote)
        {
            return Err(CoreError::Unauthorized(
                "managed asset delivery is not yet supported on Kubernetes pods",
            ));
        }
        let inline_assets = envelope
            .request
            .assets
            .iter()
            .filter(|asset| {
                !is_continuation || asset.placement != gatehouse_wire::AssetPlacement::Workspace
            })
            .cloned()
            .collect::<Vec<_>>();
        let Some(remote) = remote_assets.filter(|remote| !remote.assets.is_empty()) else {
            return Ok(orch_assets::AssetMaterializer::new(home, workspace)
                .materialize_for(envelope.request.harness, &inline_assets)?);
        };
        let filtered_remote = remote
            .assets
            .into_iter()
            .filter(|asset| {
                !is_continuation || asset.placement != gatehouse_wire::AssetPlacement::Workspace
            })
            .collect::<Vec<_>>();
        if filtered_remote.is_empty() {
            return Ok(orch_assets::AssetMaterializer::new(home, workspace)
                .materialize_for(envelope.request.harness, &inline_assets)?);
        }
        let now = crate::supervision::unix_timestamp_seconds()?;
        let home = home.to_path_buf();
        let workspace = workspace.to_path_buf();
        let source = remote.source;
        let broker = remote.broker;
        let scope = remote.scope;
        tokio::task::spawn_blocking(move || {
            let deny = super::services::DenyCredentialBroker;
            let broker_ref: &dyn orch_secrets::CredentialBroker =
                broker.as_deref().unwrap_or(&deny);
            let materializer = orch_assets::AssetMaterializer::new(&home, &workspace);
            orch_assets::fetch_and_materialize_with_inline(
                source.as_ref(),
                broker_ref,
                &scope,
                &inline_assets,
                &filtered_remote,
                &materializer,
                now,
            )
        })
        .await
        .map_err(|_| CoreError::AssetFetch(orch_assets::AssetFetchError::Unavailable))?
        .map_err(CoreError::AssetFetch)
    }

    pub(super) async fn resume_for_shutdown(session: &ManagedSession) -> Result<(), CoreError> {
        if *session.suspended.borrow() {
            session.driver.resume().await?;
            session.suspended.send_replace(false);
        }
        Ok(())
    }
}
