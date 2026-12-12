use crate::{
    PreviewAccess as _, PreviewAvailability,
    lease::{
        ReuseCriteria, build_preview_url, find_reusable_lease, install_preview_lease, preview_dto,
        probe_preview, prune_expired_leases, remove_and_revoke_lease, reuse_existing_preview,
        spawn_lease_watcher,
    },
};
use gatehouse_wire::{
    CreatePreviewRequest, EnsureValid, PreviewTunnel, PreviewTunnelList, RequestId, SessionId,
    TunnelEvent,
};
use mochiba_state::{
    Gatehouse, Principal, ServerError,
    preview::PreviewLease,
    service::{digest, now, now_ms},
};
use std::{future::Future, sync::Arc};

const PREVIEW_TTL_SECS: u64 = 3_000;
const PREVIEW_TTL_MS: u64 = 3_000_000;

pub trait PreviewStreams: Sized {
    fn create_preview(
        &self,
        actor: &Principal,
        parent_credential: &str,
        session_id: SessionId,
        request: CreatePreviewRequest,
    ) -> impl Future<Output = Result<PreviewTunnel, ServerError>> + Send;
    fn list_previews(
        &self,
        actor: &Principal,
        session_id: SessionId,
    ) -> impl Future<Output = Result<PreviewTunnelList, ServerError>> + Send;
    fn revoke_preview(
        &self,
        actor: &Principal,
        session_id: SessionId,
        preview_id: RequestId,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn tunnel_event(
        &self,
        machine: &str,
        connection: RequestId,
        event: TunnelEvent,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn preview_stream(
        &self,
        lease: Arc<PreviewLease>,
    ) -> impl Future<Output = Result<tokio::io::DuplexStream, ServerError>> + Send;
}

impl PreviewStreams for Gatehouse {
    async fn create_preview(
        &self,
        actor: &Principal,
        parent_credential: &str,
        session_id: SessionId,
        request: CreatePreviewRequest,
    ) -> Result<PreviewTunnel, ServerError> {
        request.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let (session, machine, policy) = self.ensure_preview_access(actor, session_id).await?;
        let origin = self
            .preview_origin()
            .ok_or(ServerError::Unavailable)?
            .to_owned();
        let connection = machine.connection_id.ok_or(ServerError::Unavailable)?;
        let normalized_path = request.normalized_path().to_owned();
        let parent = orch_runtime::SecretString::new(parent_credential);
        let now_secs = now();
        let criteria = ReuseCriteria {
            actor: actor.actor_id,
            session: session.id,
            machine: &machine.id,
            connection,
            port: request.port,
            parent: &parent,
            policy: policy.as_ref(),
            now_secs,
        };
        if let Some(reused) =
            reuse_existing_preview(self, &criteria, &origin, &normalized_path).await?
        {
            return Ok(reused);
        }
        let mut random = [0_u8; 32];
        getrandom::fill(&mut random).map_err(|_| ServerError::Unavailable)?;
        let token = hex::encode(random);
        let url = build_preview_url(&origin, &token, &normalized_path)?;
        let preview_id = RequestId::new();
        let created = now_secs;
        let expires = created.saturating_add(PREVIEW_TTL_SECS);
        let expires_at_unix_ms = now_ms().saturating_add(PREVIEW_TTL_MS);
        let lease = Arc::new(PreviewLease {
            preview_id,
            actor: actor.actor_id,
            session: session.id,
            profile: session.start.request.profile_id,
            machine: machine.id.clone(),
            connection,
            port: request.port,
            path: normalized_path.clone(),
            parent: parent.clone(),
            capability: orch_runtime::SecretString::new(&token),
            created,
            expires,
            expires_at_unix_ms,
            policy: policy.clone(),
        });
        let key = digest(token.as_bytes());
        let mut has_concurrent_lease = false;
        {
            let mut hub = self.previews.lock().await;
            prune_expired_leases(&mut hub, now_secs);
            if find_reusable_lease(&hub, &criteria).is_some() {
                has_concurrent_lease = true;
            } else {
                install_preview_lease(&mut hub, &key, &lease)?;
            }
        }
        if has_concurrent_lease
            && let Some(reused) =
                reuse_existing_preview(self, &criteria, &origin, &normalized_path).await?
        {
            return Ok(reused);
        }
        if has_concurrent_lease {
            let mut hub = self.previews.lock().await;
            prune_expired_leases(&mut hub, now());
            install_preview_lease(&mut hub, &key, &lease)?;
        }
        if probe_preview(self, &lease).await.is_err() {
            remove_and_revoke_lease(self, &key, &lease).await;
            return Err(ServerError::Unavailable);
        }
        if let Err(error) = spawn_lease_watcher(self.clone(), key.clone(), Arc::clone(&lease)) {
            remove_and_revoke_lease(self, &key, &lease).await;
            return Err(error);
        }
        Ok(preview_dto(&lease, url))
    }

    async fn list_previews(
        &self,
        actor: &Principal,
        session_id: SessionId,
    ) -> Result<PreviewTunnelList, ServerError> {
        match self.preview_availability(actor, session_id).await? {
            PreviewAvailability::Unavailable(reason) => {
                return Ok(PreviewTunnelList {
                    items: Vec::new(),
                    available: false,
                    unavailable_reason: Some(reason),
                });
            }
            PreviewAvailability::Available(_, _) => {}
        }
        let origin = self
            .preview_origin()
            .ok_or(ServerError::Unavailable)?
            .to_owned();
        let candidates: Vec<(String, Arc<PreviewLease>)> = {
            let mut hub = self.previews.lock().await;
            prune_expired_leases(&mut hub, now());
            hub.leases
                .iter()
                .filter(|(_, lease)| lease.actor == actor.actor_id && lease.session == session_id)
                .map(|(key, lease)| (key.clone(), Arc::clone(lease)))
                .collect()
        };
        let mut items = Vec::new();
        for (key, lease) in candidates {
            if self.ensure_preview_lease(&lease).await.is_err() {
                remove_and_revoke_lease(self, &key, &lease).await;
                continue;
            }
            if let Ok(url) =
                build_preview_url(&origin, lease.capability.expose_secret(), &lease.path)
            {
                items.push(preview_dto(&lease, url));
            }
        }
        items.sort_by_key(|item| (item.created_at, item.port));
        Ok(PreviewTunnelList {
            items,
            available: true,
            unavailable_reason: None,
        })
    }

    async fn revoke_preview(
        &self,
        actor: &Principal,
        session_id: SessionId,
        preview_id: RequestId,
    ) -> Result<(), ServerError> {
        let (_, session): (_, mochiba_state::SessionRecord) =
            self.document("sessions", &session_id.to_string()).await?;
        if session.owner_id != actor.actor_id {
            return Err(ServerError::Forbidden);
        }
        let (key, lease) = {
            let hub = self.previews.lock().await;
            let key = hub
                .by_id
                .get(&preview_id)
                .cloned()
                .ok_or(ServerError::NotFound)?;
            let lease = hub.leases.get(&key).cloned().ok_or(ServerError::NotFound)?;
            (key, lease)
        };
        if lease.actor != actor.actor_id || lease.session != session_id {
            return Err(ServerError::Forbidden);
        }
        remove_and_revoke_lease(self, &key, &lease).await;
        Ok(())
    }

    async fn tunnel_event(
        &self,
        machine: &str,
        connection: RequestId,
        event: TunnelEvent,
    ) -> Result<(), ServerError> {
        crate::stream::handle_tunnel_event(self, machine, connection, event).await
    }

    async fn preview_stream(
        &self,
        lease: Arc<PreviewLease>,
    ) -> Result<tokio::io::DuplexStream, ServerError> {
        crate::stream::open_preview_stream(self, lease).await
    }
}
