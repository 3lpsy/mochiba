//! Session tunnel runner spawning, authorization re-checks, and frame error helpers.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gatehouse_wire::SessionId;
use mochiba_egress_engine::{EgressEngine, TunnelFrame, TunnelFrameKind, serve_egress_tunnel};
use mochiba_state::{
    Gatehouse, Machine, Profile,
    egress::{GatehousePromptDecider, Tier2SessionEntry},
    now,
};
use tokio::sync::mpsc;

use crate::egress_resolvers::{GatehouseVaultSecretResolver, StreamHubEventSink};

pub(super) type SharedStreamSessions = Arc<Mutex<HashMap<u64, SessionId>>>;
const SESSION_INCOMING_CAPACITY: usize = 256;

/// Periodically verifies machine revocation, expiry, cert lifetime, and profile status.
pub(super) async fn is_machine_still_authorized(
    server: &Gatehouse,
    machine_id: &str,
    cert_expiry: u64,
) -> bool {
    if cert_expiry <= now() {
        return false;
    }
    let Ok((_, machine)) = server.document::<Machine>("machines", machine_id).await else {
        return false;
    };
    if machine.is_revoked || machine.expires_at <= now() {
        return false;
    }
    let Ok((_, profile)) = server
        .document::<Profile>("profiles", &machine.profile_id.to_string())
        .await
    else {
        return false;
    };
    profile.enabled
}

/// Ensures one per-session Tier 2 egress engine task is running for `entry`.
pub(super) fn ensure_session_runner(
    server: &Gatehouse,
    entry: &Arc<Tier2SessionEntry>,
    session_senders: &mut HashMap<SessionId, mpsc::Sender<TunnelFrame>>,
    outgoing: mpsc::Sender<TunnelFrame>,
    stream_sessions: SharedStreamSessions,
) -> mpsc::Sender<TunnelFrame> {
    if let Some(existing) = session_senders.get(&entry.session_id)
        && !existing.is_closed()
    {
        return existing.clone();
    }
    let (tx, rx) = mpsc::channel(SESSION_INCOMING_CAPACITY);
    let timeout = Duration::from_secs(u64::from(entry.context.prompt_timeout_seconds.max(5)));
    let engine = Arc::new(EgressEngine::new(
        Arc::new(GatehouseVaultSecretResolver {
            server: server.clone(),
            entry: Arc::clone(entry),
        }),
        Arc::new(StreamHubEventSink {
            server: server.clone(),
        }),
        Some(Arc::new(GatehousePromptDecider::new(
            server.clone(),
            timeout,
        ))),
    ));
    let context = Arc::clone(&entry.context);
    let cancel = entry.cancel.clone();
    let sid = entry.session_id;
    tokio::spawn(async move {
        tokio::select! {
            () = cancel.cancelled() => {}
            result = serve_egress_tunnel(engine, context, rx, outgoing) => {
                if let Err(error) = result {
                    tracing::debug!(%error, "tier 2 egress tunnel runner exited");
                }
            }
        }
        stream_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|_, &mut s| s != sid);
    });
    session_senders.insert(entry.session_id, tx.clone());
    tx
}

pub(super) fn remove_stream(map: &SharedStreamSessions, stream_id: u64) {
    map.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&stream_id);
}

pub(super) fn try_send_stream_error(
    tx: &mpsc::Sender<TunnelFrame>,
    stream_id: u64,
    session_id: &str,
    message: &str,
) {
    let _ = tx.try_send(TunnelFrame {
        stream_id,
        session_id: session_id.to_owned(),
        kind: TunnelFrameKind::Error,
        protocol: mochiba_egress_engine::TunnelProtocol::HttpConnect,
        target_host: String::new(),
        target_port: 0,
        window_delta: 0,
        error_message: message.to_owned(),
        payload: Vec::new(),
    });
}

pub(super) fn reset_close_frame(
    stream_id: u64,
    session_id: SessionId,
    protocol: mochiba_egress_engine::TunnelProtocol,
) -> TunnelFrame {
    TunnelFrame {
        stream_id,
        session_id: session_id.to_string(),
        kind: TunnelFrameKind::Close,
        protocol,
        target_host: String::new(),
        target_port: 0,
        window_delta: 0,
        error_message: "session_id mismatch".into(),
        payload: Vec::new(),
    }
}
