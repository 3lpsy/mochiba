use crate::CoreError;
use crate::session::ManagedSession;
use gatehouse_wire::{RequestId, ServiceProtocol, TunnelRequest};
use mochiba_tunnel::{RelayEgress, RelayGrant, RelayLimits, RelayPurpose, RelayScope};
use tokio::io::DuplexStream;

const TUNNEL_MAX_BYTES: u64 = 512 * 1024 * 1024;
const TUNNEL_IDLE_TIMEOUT_MS: u32 = 120_000;
const TUNNEL_WRITE_TIMEOUT_MS: u32 = 15_000;
const TUNNEL_MAX_CONNECTIONS: u8 = 16;

#[allow(clippy::too_many_arguments)]
pub(super) async fn connect_service_grant(
    session: &ManagedSession,
    orchestrator_id: &str,
    connection_id: RequestId,
    request: &TunnelRequest,
    grant_id: RequestId,
    tunnel_id: &str,
    policy_id: &str,
    policy_revision: u64,
    port: u16,
    protocol: ServiceProtocol,
    expires_at_unix_ms: u64,
) -> Result<DuplexStream, CoreError> {
    let gateway = session
        .service_gateway
        .as_ref()
        .ok_or(CoreError::Unauthorized(
            "session has no active service gateway",
        ))?;
    let scope = RelayScope {
        actor_id: request.actor_id,
        profile_id: session.profile_id,
        workspace_id: None,
        placement_id: None,
        orchestrator_id: orchestrator_id.to_owned(),
        connection_id,
        route_id: tunnel_id.to_owned(),
        route_revision: policy_revision,
        egress: RelayEgress::Orchestrator,
        purpose: RelayPurpose::RuntimeService {
            session_id: request.session_id,
            service_id: tunnel_id.to_owned(),
            service_revision: policy_revision,
            policy_id: policy_id.to_owned(),
            policy_revision,
        },
    };
    let permit = install_and_acquire(session, grant_id, &scope, expires_at_unix_ms)?;
    let mut revoked = session.tunnels_revoked.subscribe();
    let upstream = tokio::select! {
        result = gateway.connect_tunnel(
            request.actor_id,
            request.session_id,
            tunnel_id,
            policy_id,
            policy_revision,
            port,
            protocol,
        ) => result?,
        _ = revoked.changed() => return Err(CoreError::SessionUnavailable),
    };
    let (client_end, tunnel_end) = tokio::io::duplex(131_072);
    tokio::spawn(async move {
        let _ = permit.relay(tunnel_end, upstream).await;
    });
    Ok(client_end)
}

pub(super) fn install_and_acquire(
    session: &ManagedSession,
    grant_id: RequestId,
    scope: &RelayScope,
    expires_at_unix_ms: u64,
) -> Result<mochiba_tunnel::RelayPermit, CoreError> {
    let grant = RelayGrant {
        id: grant_id,
        scope: scope.clone(),
        expires_at_unix_ms,
        limits: RelayLimits {
            max_bytes: TUNNEL_MAX_BYTES,
            idle_timeout_ms: TUNNEL_IDLE_TIMEOUT_MS,
            write_timeout_ms: TUNNEL_WRITE_TIMEOUT_MS,
            max_connections: TUNNEL_MAX_CONNECTIONS,
        },
    };
    session
        .tunnel_authority
        .install(session.tunnel_controller, grant)
        .map_err(|_| CoreError::Unauthorized("tunnel grant rejected"))?;
    session
        .tunnel_authority
        .acquire(grant_id, scope)
        .map_err(|error| match error {
            mochiba_tunnel::RelayError::Capacity => CoreError::CapacityExhausted,
            _ => CoreError::Unauthorized("tunnel permit denied"),
        })
}
