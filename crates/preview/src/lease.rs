use crate::PreviewAccess as _;
use gatehouse_wire::{
    ActorId, PreviewTunnel, RequestId, ServiceProtocol, SessionId, TunnelOperation, TunnelRequest,
};
use mochiba_state::{Gatehouse, ServerError, preview::PreviewLease};
use mochiba_terminal::TerminalConnections as _;
use mochiba_tunnel::{RelayEgress, RelayGrant, RelayLimits, RelayPurpose, RelayScope};
use std::{sync::Arc, time::Duration};

const PREVIEW_REUSE_MIN_REMAINING_SECS: u64 = 300;
const MAX_PREVIEWS_PER_SESSION: usize = 8;
const MAX_GLOBAL_PREVIEWS: usize = 256;
const PREVIEW_MAX_BYTES: u64 = 512 * 1024 * 1024;
const PREVIEW_IDLE_TIMEOUT_MS: u32 = 120_000;
const PREVIEW_WRITE_TIMEOUT_MS: u32 = 15_000;
const PREVIEW_MAX_CONNECTIONS: u8 = 16;

pub(crate) fn install_preview_lease(
    hub: &mut mochiba_state::preview::PreviewHub,
    key: &str,
    lease: &Arc<PreviewLease>,
) -> Result<(), ServerError> {
    let session_count = hub
        .leases
        .values()
        .filter(|item| item.session == lease.session)
        .count();
    if session_count >= MAX_PREVIEWS_PER_SESSION {
        return Err(ServerError::Conflict);
    }
    if hub.leases.len() >= MAX_GLOBAL_PREVIEWS {
        return Err(ServerError::Unavailable);
    }
    let grant = RelayGrant {
        id: lease.preview_id,
        scope: preview_scope(lease),
        expires_at_unix_ms: lease.expires_at_unix_ms,
        limits: RelayLimits {
            max_bytes: PREVIEW_MAX_BYTES,
            idle_timeout_ms: PREVIEW_IDLE_TIMEOUT_MS,
            write_timeout_ms: PREVIEW_WRITE_TIMEOUT_MS,
            max_connections: PREVIEW_MAX_CONNECTIONS,
        },
    };
    hub.authority
        .install(hub.controller, grant)
        .map_err(|_| ServerError::Unavailable)?;
    hub.leases.insert(key.to_owned(), Arc::clone(lease));
    hub.by_id.insert(lease.preview_id, key.to_owned());
    Ok(())
}

pub(crate) struct ReuseCriteria<'a> {
    pub(crate) actor: ActorId,
    pub(crate) session: SessionId,
    pub(crate) machine: &'a str,
    pub(crate) connection: RequestId,
    pub(crate) port: u16,
    pub(crate) parent: &'a orch_runtime::SecretString,
    pub(crate) policy: Option<&'a (String, u64)>,
    pub(crate) now_secs: u64,
}

pub(crate) fn find_reusable_lease(
    hub: &mochiba_state::preview::PreviewHub,
    criteria: &ReuseCriteria<'_>,
) -> Option<(String, Arc<PreviewLease>)> {
    let min_expiry = criteria
        .now_secs
        .saturating_add(PREVIEW_REUSE_MIN_REMAINING_SECS);
    hub.leases
        .iter()
        .find(|(_, current)| {
            current.expires > min_expiry
                && current.actor == criteria.actor
                && current.session == criteria.session
                && current.machine == criteria.machine
                && current.connection == criteria.connection
                && current.port == criteria.port
                && current.parent == *criteria.parent
                && current.policy.as_ref() == criteria.policy
        })
        .map(|(key, lease)| (key.clone(), Arc::clone(lease)))
}

pub(crate) async fn reuse_existing_preview(
    server: &Gatehouse,
    criteria: &ReuseCriteria<'_>,
    origin: &str,
    normalized_path: &str,
) -> Result<Option<PreviewTunnel>, ServerError> {
    let existing = {
        let mut hub = server.previews.lock().await;
        prune_expired_leases(&mut hub, criteria.now_secs);
        find_reusable_lease(&hub, criteria)
    };
    let Some((key, current)) = existing else {
        return Ok(None);
    };
    let mut next = (*current).clone();
    next.path = normalized_path.to_owned();
    let url = build_preview_url(origin, next.capability.expose_secret(), &next.path)?;
    let updated = Arc::new(next);
    {
        let mut hub = server.previews.lock().await;
        if !hub.leases.contains_key(&key) {
            return Ok(None);
        }
        hub.leases.insert(key.clone(), Arc::clone(&updated));
    }
    if probe_preview(server, &updated).await.is_err() {
        remove_and_revoke_lease(server, &key, &updated).await;
        return Err(ServerError::Unavailable);
    }
    Ok(Some(preview_dto(&updated, url)))
}

pub(crate) fn preview_scope(lease: &PreviewLease) -> RelayScope {
    RelayScope {
        actor_id: lease.actor,
        profile_id: lease.profile,
        workspace_id: None,
        placement_id: None,
        orchestrator_id: lease.machine.clone(),
        connection_id: lease.connection,
        route_id: format!("preview-{}", lease.port),
        route_revision: 1,
        egress: RelayEgress::Orchestrator,
        purpose: RelayPurpose::SessionPreview {
            session_id: lease.session,
            port: lease.port,
            protocol: ServiceProtocol::Http,
        },
    }
}

pub(crate) fn build_preview_url(
    origin: &str,
    token: &str,
    path: &str,
) -> Result<String, ServerError> {
    let full = format!("{origin}/p/{token}{path}");
    let parsed = url::Url::parse(&full).map_err(|_| ServerError::Invalid)?;
    if parsed.origin().ascii_serialization() != origin {
        return Err(ServerError::Invalid);
    }
    Ok(full)
}

pub(crate) fn preview_dto(lease: &PreviewLease, url: String) -> PreviewTunnel {
    PreviewTunnel {
        preview_id: lease.preview_id,
        session_id: lease.session,
        port: lease.port,
        path: lease.path.clone(),
        url,
        created_at: lease.created,
        expires_at: lease.expires,
    }
}

pub(crate) fn prune_expired_leases(hub: &mut mochiba_state::preview::PreviewHub, now_secs: u64) {
    let expired: Vec<String> = hub
        .leases
        .iter()
        .filter(|(_, lease)| lease.expires <= now_secs)
        .map(|(key, _)| key.clone())
        .collect();
    for key in expired {
        if let Some(lease) = hub.leases.remove(&key) {
            hub.by_id.remove(&lease.preview_id);
            let _ = hub.authority.revoke(hub.controller, lease.preview_id);
        }
    }
}

pub(crate) async fn probe_preview(
    server: &Gatehouse,
    lease: &Arc<PreviewLease>,
) -> Result<(), ServerError> {
    let stream = tokio::time::timeout(
        Duration::from_secs(5),
        crate::stream::open_preview_stream(server, Arc::clone(lease)),
    )
    .await
    .map_err(|_| ServerError::Unavailable)??;
    drop(stream);
    Ok(())
}

pub(crate) async fn remove_and_revoke_lease(server: &Gatehouse, key: &str, lease: &PreviewLease) {
    {
        let mut hub = server.previews.lock().await;
        hub.leases.remove(key);
        hub.by_id.remove(&lease.preview_id);
        hub.streams
            .retain(|_, stream| stream.lease.preview_id != lease.preview_id);
        let _ = hub.authority.revoke(hub.controller, lease.preview_id);
    }
    if let Ok(sender) = server.editor_sender(&lease.machine, lease.connection).await {
        let _ = sender.try_send(orch_control::ServerMessage::Tunnel(TunnelRequest {
            stream_id: RequestId::new(),
            session_id: lease.session,
            actor_id: lease.actor,
            operation: TunnelOperation::Revoke {
                grant_id: lease.preview_id,
            },
        }));
    }
}

pub(crate) fn spawn_lease_watcher(
    watcher: Gatehouse,
    key: String,
    lease: Arc<PreviewLease>,
) -> Result<(), ServerError> {
    let http = watcher.http.clone();
    http.spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let is_present = watcher
                .previews
                .lock()
                .await
                .by_id
                .contains_key(&lease.preview_id);
            if !is_present {
                break;
            }
            if watcher.ensure_preview_lease(&lease).await.is_err() {
                remove_and_revoke_lease(&watcher, &key, &lease).await;
                break;
            }
        }
    })
}
