use crate::Gatehouse;
use gatehouse_wire::{ActorId, ProfileId, RequestId, SessionId, TunnelOperation, TunnelRequest};
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::mpsc;

#[derive(Clone)]
pub struct PreviewLease {
    pub preview_id: RequestId,
    pub actor: ActorId,
    pub session: SessionId,
    pub profile: ProfileId,
    pub machine: String,
    pub connection: RequestId,
    pub port: u16,
    pub path: String,
    pub parent: orch_runtime::SecretString,
    pub capability: orch_runtime::SecretString,
    pub created: u64,
    pub expires: u64,
    pub expires_at_unix_ms: u64,
    pub policy: Option<(String, u64)>,
}

pub struct PreviewStream {
    pub lease: Arc<PreviewLease>,
    pub output: mpsc::Sender<TunnelOperation>,
}

pub struct PreviewHub {
    pub controller: ActorId,
    pub leases: BTreeMap<String, Arc<PreviewLease>>,
    pub by_id: BTreeMap<RequestId, String>,
    pub streams: BTreeMap<RequestId, PreviewStream>,
    pub authority: mochiba_tunnel::RelayAuthority,
}

impl PreviewHub {
    pub fn new() -> Self {
        let controller = ActorId::new();
        let authority = mochiba_tunnel::RelayAuthority::new(controller, 256)
            .expect("valid preview relay authority parameters");
        Self {
            controller,
            leases: BTreeMap::new(),
            by_id: BTreeMap::new(),
            streams: BTreeMap::new(),
            authority,
        }
    }
}

impl Default for PreviewHub {
    fn default() -> Self {
        Self::new()
    }
}

impl Gatehouse {
    /// Removes all preview leases for a session, revokes active relays, and notifies the worker.
    pub async fn revoke_session_previews(&self, session_id: SessionId) {
        let revoked: Vec<(String, RequestId, ActorId, RequestId)> = {
            let mut hub = self.previews.lock().await;
            let keys: Vec<String> = hub
                .leases
                .iter()
                .filter(|(_, lease)| lease.session == session_id)
                .map(|(key, _)| key.clone())
                .collect();
            let mut removed = Vec::with_capacity(keys.len());
            for key in keys {
                if let Some(lease) = hub.leases.remove(&key) {
                    hub.by_id.remove(&lease.preview_id);
                    removed.push((
                        lease.machine.clone(),
                        lease.connection,
                        lease.actor,
                        lease.preview_id,
                    ));
                }
            }
            hub.streams
                .retain(|_, stream| stream.lease.session != session_id);
            let _ = hub.authority.revoke_session(hub.controller, session_id);
            removed
        };
        if revoked.is_empty() {
            return;
        }
        let terminals = self.terminals.lock().await;
        for (machine, connection, actor, grant_id) in revoked {
            if let Some((current, sender)) = terminals.connections.get(&machine)
                && *current == connection
            {
                let _ = sender.try_send(orch_control::ServerMessage::Tunnel(TunnelRequest {
                    stream_id: RequestId::new(),
                    session_id,
                    actor_id: actor,
                    operation: TunnelOperation::Revoke { grant_id },
                }));
            }
        }
    }

    /// Removes preview leases and revokes relays bound to a disconnected worker connection.
    pub async fn disconnect_previews(&self, machine_id: &str, connection: RequestId) {
        let mut hub = self.previews.lock().await;
        let keys: Vec<String> = hub
            .leases
            .iter()
            .filter(|(_, lease)| lease.machine == machine_id && lease.connection == connection)
            .map(|(key, _)| key.clone())
            .collect();
        let mut ids = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some(lease) = hub.leases.remove(&key) {
                hub.by_id.remove(&lease.preview_id);
                ids.push(lease.preview_id);
            }
        }
        hub.streams.retain(|_, stream| {
            stream.lease.machine != machine_id || stream.lease.connection != connection
        });
        for preview_id in ids {
            let _ = hub.authority.revoke(hub.controller, preview_id);
        }
    }
}
