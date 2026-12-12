use super::grant::{connect_service_grant, install_and_acquire};
use crate::CoreError;
use crate::manager::state::{SessionManager, SessionSlot};
use crate::session::ManagedSession;
use gatehouse_wire::{
    ActorId, EnsureValid, ExecutionTarget, RequestId, ServiceProtocol, SessionAction, SessionId,
    TunnelRequest, TunnelTarget,
};
use mochiba_tunnel::{RelayEgress, RelayPurpose, RelayScope};
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::io::DuplexStream;
use tokio::net::TcpStream;

impl SessionManager {
    /// Opens a bounded, revocable tunnel stream for a running session's loopback or service grant.
    pub async fn tunnel_connect(
        &self,
        orchestrator_id: &str,
        connection_id: RequestId,
        request: &TunnelRequest,
        grant_id: RequestId,
        target: &TunnelTarget,
        expires_at_unix_ms: u64,
    ) -> Result<DuplexStream, CoreError> {
        if !self.is_service_tunnels_enabled {
            return Err(CoreError::Unauthorized(
                "service tunnels are not enabled on this orchestrator",
            ));
        }
        request.ensure_valid()?;
        grant_id.ensure_valid()?;
        target.ensure_valid()?;
        let session = self.running_session(request.session_id).await?;
        if session.is_stopping()
            || session.is_stopped()
            || *session.suspended.borrow()
            || *session.tunnels_revoked.borrow()
        {
            return Err(CoreError::SessionUnavailable);
        }
        if session.owner_id() != request.actor_id {
            return Err(CoreError::Unauthorized("tunnel owner required"));
        }
        match target {
            TunnelTarget::SessionLoopback { port, protocol } => {
                self.connect_session_loopback(
                    &session,
                    orchestrator_id,
                    connection_id,
                    request,
                    grant_id,
                    *port,
                    *protocol,
                    expires_at_unix_ms,
                )
                .await
            }
            TunnelTarget::ServiceGrant {
                tunnel_id,
                policy_id,
                policy_revision,
                port,
                protocol,
            } => {
                connect_service_grant(
                    &session,
                    orchestrator_id,
                    connection_id,
                    request,
                    grant_id,
                    tunnel_id,
                    policy_id,
                    *policy_revision,
                    *port,
                    *protocol,
                    expires_at_unix_ms,
                )
                .await
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn connect_session_loopback(
        &self,
        session: &ManagedSession,
        orchestrator_id: &str,
        connection_id: RequestId,
        request: &TunnelRequest,
        grant_id: RequestId,
        port: u16,
        protocol: ServiceProtocol,
        expires_at_unix_ms: u64,
    ) -> Result<DuplexStream, CoreError> {
        if !matches!(
            session.terminal_context.execution,
            ExecutionTarget::Local { .. }
        ) || !session.is_action_allowed(SessionAction::Observe)
            || !session.is_action_allowed(SessionAction::Terminal)
        {
            return Err(CoreError::Unauthorized(
                "session loopback preview requires local execution with observe and terminal grants",
            ));
        }
        if port < gatehouse_wire::MIN_PREVIEW_PORT || self.is_loopback_port_blocked(port).await {
            return Err(CoreError::Unauthorized("loopback port is not permitted"));
        }
        let scope = RelayScope {
            actor_id: request.actor_id,
            profile_id: session.profile_id,
            workspace_id: None,
            placement_id: None,
            orchestrator_id: orchestrator_id.to_owned(),
            connection_id,
            route_id: format!("preview-{port}"),
            route_revision: 1,
            egress: RelayEgress::Orchestrator,
            purpose: RelayPurpose::SessionPreview {
                session_id: request.session_id,
                port,
                protocol,
            },
        };
        let permit = install_and_acquire(session, grant_id, &scope, expires_at_unix_ms)?;
        let mut revoked = session.tunnels_revoked.subscribe();
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let tcp = tokio::select! {
            result = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(addr)) => {
                result
                    .map_err(|_| CoreError::SessionUnavailable)?
                    .map_err(|error| CoreError::io("connect session preview", error))?
            }
            _ = revoked.changed() => return Err(CoreError::SessionUnavailable),
        };
        let (client_end, tunnel_end) = tokio::io::duplex(131_072);
        tokio::spawn(async move {
            let _ = permit.relay(tunnel_end, tcp).await;
        });
        Ok(client_end)
    }

    pub async fn tunnel_revoke(
        &self,
        actor: ActorId,
        session_id: SessionId,
        grant_id: RequestId,
    ) -> Result<(), CoreError> {
        let session = self.running_session(session_id).await?;
        if session.owner_id() != actor {
            return Err(CoreError::Unauthorized("tunnel owner required"));
        }
        session
            .tunnel_authority
            .revoke(session.tunnel_controller, grant_id)
            .map_err(|_| CoreError::Unauthorized("could not revoke tunnel grant"))
    }

    /// Revokes active tunnel relays across all running sessions when the control stream drops.
    pub async fn close_tunnels(&self) {
        let sessions: Vec<_> = self
            .state
            .lock()
            .await
            .sessions
            .values()
            .filter_map(|slot| match slot {
                SessionSlot::Running(session) => Some(session.clone()),
                SessionSlot::Starting { .. } => None,
            })
            .collect();
        for session in sessions {
            session.disconnect_tunnels();
        }
    }

    async fn is_loopback_port_blocked(&self, port: u16) -> bool {
        if self.reserved_loopback_ports.contains(&port) {
            return true;
        }
        let state = self.state.lock().await;
        if state
            .starting_internal_ports
            .values()
            .any(|ports| ports.contains(&port))
        {
            return true;
        }
        state.sessions.values().any(|slot| match slot {
            SessionSlot::Running(session) => session.internal_loopback_ports.contains(&port),
            SessionSlot::Starting { .. } => false,
        })
    }
}
