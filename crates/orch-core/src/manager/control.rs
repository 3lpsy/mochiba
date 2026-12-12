use std::collections::BTreeSet;
use std::sync::Arc;

use gatehouse_wire::{CommandEnvelope, EnsureValid, HarnessCommand, SessionId};

use super::state::{CommandOutcome, SessionManager, SessionSlot};
use crate::CoreError;
use crate::receipt::ReceiptFingerprint;
use crate::session::ManagedSession;
use crate::supervision::unix_timestamp_seconds;

impl SessionManager {
    pub async fn send_command(
        &self,
        envelope: CommandEnvelope,
    ) -> Result<CommandOutcome, CoreError> {
        let session_id = envelope.session_id.to_string();
        gatehouse_trace_context::Unit::new(gatehouse_trace_context::Operation::SessionCommand)
            .with_session(&session_id)
            .with_action(envelope.command.action().as_str())
            .run_reported(
                async {
                    envelope.ensure_valid()?;
                    let session = self.running_session(envelope.session_id).await?;
                    self.policy.authorize_command(&envelope, &session)?;
                    let fingerprint = ReceiptFingerprint::encode(&envelope.command)?;
                    let mut receipts = session.command_receipts.lock().await;
                    if let Some(existing) = receipts.get(&envelope.command_id) {
                        if existing == &fingerprint {
                            return Ok(CommandOutcome { is_replayed: true });
                        }
                        return Err(CoreError::Conflict("command ID was reused"));
                    }
                    let is_terminate = envelope.command == HarnessCommand::Terminate;
                    if !is_terminate
                        && (*session.suspended.borrow()
                            || session.is_stopping()
                            || session.is_event_stream_failed())
                    {
                        return Err(CoreError::SessionUnavailable);
                    }
                    if is_terminate {
                        if let Some(secrets) = &session.egress_secrets {
                            secrets.revoke(&[]);
                        }
                        session.shutdown_network_prompts();
                        session.shutdown_tunnels();
                        if !session.is_stopping() {
                            Self::resume_for_shutdown(&session).await?;
                            if let Some(secrets) = &session.egress_secrets {
                                secrets.revoke(&[]);
                            }
                            session.shutdown_network_prompts();
                            session.shutdown_tunnels();
                            session.ensure_stopping();
                            session.driver.send(HarnessCommand::Terminate).await?;
                        }
                        // Keep the slot and stopping state until every cleanup operation can be acknowledged.
                        session.driver.ensure_terminated().await?;
                        self.finish_session(&session).await?;
                    } else if let HarnessCommand::RespondNetworkPrompt {
                        request_id,
                        decision,
                    } = envelope.command
                    {
                        let prompts = session.network_prompts.as_ref().ok_or(
                            CoreError::Conflict("session has no active network policy proxy"),
                        )?;
                        prompts
                            .respond(request_id, decision)
                            .map_err(|error| match error {
                                orch_network::NetworkError::PromptNotFound => {
                                    CoreError::Conflict("network prompt is no longer pending")
                                }
                                other => CoreError::Network(other),
                            })?;
                    } else {
                        if let HarnessCommand::SendMessage { turn_id, .. }
                        | HarnessCommand::SendRichMessage { turn_id, .. } = envelope.command
                        {
                            *session
                                .latest_turn
                                .lock()
                                .map_err(|_| CoreError::SessionUnavailable)? = Some(turn_id);
                        }
                        session.driver.send(envelope.command.clone()).await?;
                    }
                    receipts.insert(envelope.command_id, fingerprint);
                    Ok(CommandOutcome { is_replayed: false })
                },
                CoreError::reason,
            )
            .await
    }

    pub async fn ensure_stopped(&self) -> Result<(), CoreError> {
        let _shutdown = self.shutdown.lock().await;
        self.state.lock().await.is_stopping = true;
        let mut attempted = BTreeSet::new();
        let mut first_error = None;
        loop {
            let state_changed = self.state_changed.notified();
            let (sessions, has_starting) = {
                let state = self.state.lock().await;
                let sessions = state
                    .sessions
                    .values()
                    .filter_map(|slot| match slot {
                        SessionSlot::Running(session)
                            if !attempted.contains(&session.session_id()) =>
                        {
                            Some(session.clone())
                        }
                        SessionSlot::Running(_) | SessionSlot::Starting { .. } => None,
                    })
                    .collect::<Vec<_>>();
                let has_starting = state
                    .sessions
                    .values()
                    .any(|slot| matches!(slot, SessionSlot::Starting { .. }));
                (sessions, has_starting)
            };
            if sessions.is_empty() {
                if has_starting {
                    state_changed.await;
                    continue;
                }
                break;
            }
            for session in sessions {
                attempted.insert(session.session_id());
                let receipts = session.command_receipts.lock().await;
                if let Err(error) = Self::resume_for_shutdown(&session).await {
                    first_error.get_or_insert(error);
                    continue;
                }
                if let Some(secrets) = &session.egress_secrets {
                    secrets.revoke(&[]);
                }
                session.shutdown_network_prompts();
                session.shutdown_tunnels();
                session.ensure_stopping();
                if let Err(error) = session.driver.ensure_terminated().await {
                    if first_error.is_none() {
                        first_error = Some(error.into());
                    }
                    continue;
                }
                if let Err(error) = self.finish_session(&session).await
                    && first_error.is_none()
                {
                    first_error = Some(error);
                }
                drop(receipts);
            }
        }
        if let Err(error) = self.ensure_reconciled().await
            && first_error.is_none()
        {
            first_error = Some(error);
        }
        if let Some(error) = first_error {
            Err(error)
        } else {
            Ok(())
        }
    }

    pub async fn session_count(&self) -> usize {
        self.state.lock().await.sessions.len()
    }

    pub async fn is_stopping(&self) -> bool {
        self.state.lock().await.is_stopping
    }

    /// Immediately evicts cached Tier 1 egress secrets for a running session.
    pub async fn revoke_session_credentials(
        &self,
        session_id: SessionId,
        credential_ids: &[String],
    ) {
        if let Ok(session) = self.running_session(session_id).await
            && let Some(secrets) = &session.egress_secrets
        {
            secrets.revoke(credential_ids);
        }
    }

    /// Applies a live egress policy rule delta to a running Tier 1 session.
    pub async fn apply_session_network_delta(
        &self,
        session_id: SessionId,
        rule: gatehouse_wire::EgressRule,
    ) -> Result<(), CoreError> {
        let session = self.running_session(session_id).await?;
        let Some(policy) = &session.egress_policy else {
            return Err(CoreError::Conflict(
                "session does not have a mutable egress policy",
            ));
        };
        let mut guard = policy.write().await;
        guard
            .add_session_rule(rule)
            .map_err(|err| CoreError::Network(orch_network::NetworkError::Invalid(err.to_string())))
    }

    pub(super) async fn running_session(
        &self,
        session_id: SessionId,
    ) -> Result<Arc<ManagedSession>, CoreError> {
        match self.state.lock().await.sessions.get(&session_id) {
            Some(SessionSlot::Running(session)) => Ok(session.clone()),
            Some(SessionSlot::Starting { .. }) => {
                Err(CoreError::Conflict("session is still starting"))
            }
            None => Err(CoreError::SessionUnavailable),
        }
    }

    async fn finish_session(&self, session: &ManagedSession) -> Result<(), CoreError> {
        let session_id = session.session_id().to_string();
        gatehouse_trace_context::Unit::new(gatehouse_trace_context::Operation::SessionCleanup)
            .with_session(&session_id)
            .run_reported(
                async {
                    if let Some(secrets) = &session.egress_secrets {
                        secrets.revoke(&[]);
                    }
                    session.shutdown_network_prompts();
                    session.shutdown_tunnels();
                    session.abort_driver_pump();
                    Self::close_session_terminals(session).await?;
                    if let Some(mut bridge) = session.mcp_bridge.lock().await.take() {
                        bridge.shutdown().await;
                    }
                    let mut external_proxies =
                        std::mem::take(&mut *session.external_mcp_proxies.lock().await);
                    crate::manager::external_mcp::shutdown_proxies(&mut external_proxies).await;
                    let mut assets = session.assets.lock().await;
                    if let Some(assets) = assets.as_mut() {
                        // Shared workspace files are retained; deletion needs exclusive ownership.
                        assets.cleanup_workspace()?;
                    }
                    self.sync_refreshed_auth(session).await;
                    self.paths.cleanup_home(&session.home)?;
                    assets.take();
                    drop(assets);
                    let now = unix_timestamp_seconds()?;
                    let mut state = self.state.lock().await;
                    let mut next = state.snapshot.clone();
                    next.active_sessions.remove(&session.session_id());
                    next.retired_sessions.insert(session.session_id(), now);
                    self.ledger.save(&mut next, now)?;
                    state.snapshot = next;
                    state.sessions.remove(&session.session_id());
                    #[cfg(target_os = "linux")]
                    if !state.is_stopping
                        && session.is_action_allowed(gatehouse_wire::SessionAction::BrowseFiles)
                        && let Some(fs) = session.filesystem.0.as_ref()
                        && fs.is_root_linked()
                        && let Ok(stopped) = fs.as_stopped_read_only()
                    {
                        let id = session.session_id();
                        if state
                            .retained_filesystems
                            .insert(
                                id,
                                super::state::RetainedFilesystem {
                                    owner_id: session.owner_id(),
                                    allowed_actions: session.allowed_actions().clone(),
                                    filesystem: Arc::new(stopped),
                                },
                            )
                            .is_none()
                        {
                            state.retained_order.push_back(id);
                        }
                        while state.retained_filesystems.len()
                            > super::state::MAX_RETAINED_FILESYSTEMS
                        {
                            if let Some(evicted) = state.retained_order.pop_front() {
                                state.retained_filesystems.remove(&evicted);
                            } else {
                                break;
                            }
                        }
                    }
                    drop(state);
                    self.state_changed.notify_one();
                    Ok(())
                },
                CoreError::reason,
            )
            .await
    }
}
