pub(super) type WorkerEvent = (
    gatehouse_wire::EventEnvelope,
    Option<mochiba_checkpoint::PackedWorkspace>,
);
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

use super::model::ControlLoop;
use super::state::ReplayState;
use crate::{ClientMessage, ControlConnection, ControlError, ServerMessage};

impl ControlLoop {
    /// Replay committed events across reconnects and stop owned sessions on shutdown.
    pub async fn run(&self, mut shutdown: watch::Receiver<bool>) -> Result<(), ControlError> {
        tracing::info!(orchestrator_id = %self.config.heartbeat.orchestrator_id, "control loop starting");
        let _guard = self
            .run_lock
            .try_lock()
            .map_err(|_| ControlError::Unavailable)?;
        let mut tasks = JoinSet::new();
        let (events, mut receiver) = mpsc::channel(16);
        let mut state = match &self.spool {
            Some(spool) => spool.load()?,
            None => ReplayState::default(),
        };
        state.spool.clone_from(&self.spool);
        state.recover_intent()?;
        self.reconcile_startup().await?;
        let result = self
            .run_inner(
                &mut shutdown,
                &events,
                &mut receiver,
                &mut tasks,
                &mut state,
            )
            .await;
        tasks.abort_all();
        let cleanup = self
            .manager
            .ensure_stopped()
            .await
            .map_err(|_| ControlError::Dispatch);
        if let Err(error) = &cleanup {
            tracing::error!(%error, "session shutdown failed");
        }
        tracing::info!("control loop stopped");
        result.and(cleanup)
    }

    async fn run_inner(
        &self,
        shutdown: &mut watch::Receiver<bool>,
        events: &mpsc::Sender<WorkerEvent>,
        receiver: &mut mpsc::Receiver<WorkerEvent>,
        tasks: &mut JoinSet<()>,
        state: &mut ReplayState,
    ) -> Result<(), ControlError> {
        let runtime_epoch = gatehouse_wire::RequestId::new();
        // Keep the Tier 1 telemetry channel alive across control-plane reconnects.
        let (egress_send, mut egress_receive) =
            mpsc::channel::<mochiba_egress_engine::EgressTrafficBatchPayload>(64);
        loop {
            if *shutdown.borrow() {
                return Ok(());
            }
            let hello = ClientMessage::Hello {
                heartbeat: self.config.heartbeat.clone(),
                acknowledged_assignment: state.assignments,
                runtime_epoch,
            };
            let generation = self.connector.generation();
            let connection = tokio::select! {
                result = gatehouse_trace_context::operation_result(
                    gatehouse_trace_context::Operation::ControlConnect, self.connector.connect(hello)) => result,
                _ = shutdown.changed() => return Ok(()),
            };
            match connection {
                Ok(mut connection) => {
                    tracing::info!("control connection established");
                    let result = self
                        .connected(
                            connection.as_mut(),
                            shutdown,
                            events,
                            receiver,
                            &egress_send,
                            &mut egress_receive,
                            tasks,
                            state,
                        )
                        .await;
                    self.manager.close_tunnels().await;
                    self.manager
                        .close_terminals()
                        .await
                        .map_err(|_| ControlError::Dispatch)?;
                    match result {
                        Ok(()) => return Ok(()),
                        Err(ControlError::Unavailable) => {
                            tracing::warn!(
                                reason = "transport_unavailable",
                                "control connection lost; retrying"
                            );
                        }
                        Err(ControlError::Unauthorized)
                            if self.connector.generation() != generation => {}
                        Err(error) => {
                            tracing::error!(%error, "control connection failed");
                            return Err(error);
                        }
                    }
                }
                Err(ControlError::Unavailable) => {
                    tracing::warn!(
                        reason = "transport_unavailable",
                        "control connection lost; retrying"
                    );
                }
                Err(error) => {
                    tracing::error!(%error, "control connection failed");
                    return Err(error);
                }
            }
            tokio::select! {
                () = tokio::time::sleep(self.config.reconnect_delay) => {},
                _ = shutdown.changed() => return Ok(()),
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn connected(
        &self,
        connection: &mut dyn ControlConnection,
        shutdown: &mut watch::Receiver<bool>,
        events: &mpsc::Sender<WorkerEvent>,
        receiver: &mut mpsc::Receiver<WorkerEvent>,
        egress_send: &mpsc::Sender<mochiba_egress_engine::EgressTrafficBatchPayload>,
        egress_receive: &mut mpsc::Receiver<mochiba_egress_engine::EgressTrafficBatchPayload>,
        tasks: &mut JoinSet<()>,
        state: &mut ReplayState,
    ) -> Result<(), ControlError> {
        let connection_id = gatehouse_wire::RequestId::new();
        let (editor_send, mut editor_receive) = mpsc::channel(64);
        let mut editors = super::editor::EditorStreams::default();
        let (tunnel_send, mut tunnel_receive) = mpsc::channel(64);
        let mut tunnels = super::tunnel::TunnelStreams::default();
        let (terminal_send, mut terminal_receive) = mpsc::channel(16);
        let mut terminal_tasks = JoinSet::new();
        let generation = connection.generation();
        for (_, _, message) in &state.pending {
            connection.send(message.clone()).await?;
        }
        let mut heartbeat = tokio::time::interval(self.config.heartbeat_interval);
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = shutdown.changed() => return Ok(()),
                _ = heartbeat.tick() => {
                    if self.connector.generation() != generation { return Err(ControlError::Unavailable); }
                    connection.send(ClientMessage::Heartbeat(self.config.heartbeat.clone())).await?;
                },
                Some(event)=editor_receive.recv()=>connection.send(ClientMessage::Editor(event)).await?,
                Some(event)=tunnel_receive.recv()=>connection.send(ClientMessage::Tunnel(event)).await?,
                Some(event)=terminal_receive.recv()=>connection.send(ClientMessage::Terminal(event)).await?,
                Some(batch) = egress_receive.recv() => {
                    if !batch.events.is_empty() || batch.dropped > 0 {
                        let _ = connection.send(ClientMessage::EgressTrafficBatch {
                            session_id: batch.session_id,
                            events: batch.events,
                            dropped: batch.dropped,
                        }).await;
                    }
                }
                Some((event,workspace)) = receiver.recv() => {
                    let sequence = state.events.checked_add(1).ok_or(ControlError::Backpressure)?;
                    let message=if let Some(workspace)=workspace{
                        let item=ClientMessage::TurnCheckpoint{sequence,envelope:event.clone(),workspace};
                        if serde_json::to_vec(&item).is_ok_and(|value|value.len()<=self.config.max_pending_bytes.saturating_sub(state.bytes)){item}else{ClientMessage::Event{sequence,envelope:event}}
                    }else{ClientMessage::Event{sequence,envelope:event}};
                    state.push(message.clone(), self.config.max_pending_events, self.config.max_pending_bytes)?;
                    connection.send(message).await?;
                }
                result = connection.receive() => {
                    let message = result?.ok_or(ControlError::Unavailable)?;
                    message.ensure_valid()?;
                    match message {
                        ServerMessage::Editor(request)=>editors.dispatch(self.manager.clone(),request,editor_send.clone()).await,
                        ServerMessage::Tunnel(request)=>tunnels.dispatch(&self.config.heartbeat.orchestrator_id,connection_id,self.manager.clone(),request,tunnel_send.clone()).await,
                        ServerMessage::Terminal(request)=>{let response=self.terminal_request(request,&terminal_send,&mut terminal_tasks).await;connection.send(ClientMessage::Terminal(response)).await?;},
                        ServerMessage::Drain => return Ok(()),
                        ServerMessage::RevokeSessionCredentials { session_id, credential_ids } => {
                            self.manager
                                .revoke_session_credentials(session_id, &credential_ids)
                                .await;
                        }
                        ServerMessage::SessionNetworkDelta { session_id, rule } => {
                            if let Err(error) = self
                                .manager
                                .apply_session_network_delta(session_id, rule)
                                .await
                            {
                                tracing::warn!(session_id = %session_id, %error, "failed to apply session network delta");
                            }
                        }
                        ServerMessage::AcknowledgeEvents { through_sequence } => {
                            let acked_usage = state.acknowledge(through_sequence)?;
                            if !acked_usage.is_empty() {
                                match self.manager.acknowledge_usage(&acked_usage).await {
                                    Ok(compacted) => tracing::debug!(
                                        compacted,
                                        "compacted acknowledged usage observations"
                                    ),
                                    Err(error) => tracing::warn!(
                                        %error,
                                        "failed to compact acknowledged usage observations"
                                    ),
                                }
                            }
                        }
                        assignment => {
                            let result = self.dispatch(assignment, events, egress_send, tasks, state).await?;
                            connection.send(result).await?;
                        }
                    }
                }
                Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                Some(_) = terminal_tasks.join_next(), if !terminal_tasks.is_empty() => {}
            }
        }
    }

    pub(super) fn read_events(
        &self,
        actor: gatehouse_wire::ActorId,
        session: gatehouse_wire::SessionId,
        sender: mpsc::Sender<WorkerEvent>,
        tasks: &mut JoinSet<()>,
    ) {
        let manager = std::sync::Arc::clone(&self.manager);
        tasks.spawn(async move {
            while let Ok(Some(event)) = manager.next_event(actor, session).await {
                let workspace = match event.event {
                    gatehouse_wire::HarnessEvent::TurnCompleted { turn_id, .. } => {
                        let _ = manager.sync_session_auth(actor, session).await;
                        manager
                            .capture_workspace_checkpoint(actor, session, Some(turn_id))
                            .await
                    }
                    gatehouse_wire::HarnessEvent::Ready { .. } => {
                        manager
                            .capture_workspace_checkpoint(actor, session, None)
                            .await
                    }
                    _ => None,
                };
                if sender.send((event, workspace)).await.is_err() {
                    break;
                }
            }
            let _ = manager.sync_session_auth(actor, session).await;
        });
    }
}
