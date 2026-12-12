use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::Arc;

use async_trait::async_trait;
use gatehouse_wire::{EgressPlacement, NetworkPolicy, NetworkPolicyMode, SessionId, TlsInspection};
use tokio::sync::{RwLock, mpsc};

use super::serve_tunnel_loop;
use crate::policy::compile_policy;
use crate::resolver::EgressResolver;
use crate::telemetry::NullEventSink;
use crate::{
    EgressEngine, EgressError, EgressSessionContext, ResolvedSecret, SecretResolver, TunnelFrame,
    TunnelFrameKind, TunnelProtocol,
};

struct EmptySecrets;
#[async_trait]
impl SecretResolver for EmptySecrets {
    async fn resolve(&self, _s: SessionId, slot: &str) -> Result<ResolvedSecret, EgressError> {
        Err(EgressError::SecretUnavailable(slot.into()))
    }
}

struct DummyResolver;
#[async_trait]
impl EgressResolver for DummyResolver {
    async fn resolve_host(&self, _h: &str) -> Result<Vec<IpAddr>, EgressError> {
        Ok(vec![IpAddr::from([93, 184, 216, 34])])
    }
}

#[tokio::test]
async fn tunnel_server_rejects_cross_session_frame_smuggling() {
    let policy = NetworkPolicy {
        id: "p1".into(),
        revision: 1,
        mode: NetworkPolicyMode::DefaultDeny,
        tls: TlsInspection::Passthrough,
        allow: Vec::new(),
        deny: Vec::new(),
        rules: Vec::new(),
        placement: EgressPlacement::Gatehouse,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: Vec::new(),
    };
    let compiled = compile_policy(policy).unwrap();
    let session_id = SessionId::new();
    let engine = Arc::new(EgressEngine::new(
        Arc::new(EmptySecrets),
        Arc::new(NullEventSink),
        None,
    ));
    let ctx = Arc::new(EgressSessionContext {
        session_id,
        policy: Arc::new(RwLock::new(compiled)),
        bindings: Vec::new(),
        session_ca: None,
        placement: EgressPlacement::Gatehouse,
        upstream_ca_pems: Vec::new(),
        prompt_timeout_seconds: 60,
        policy_label: None,
    });

    let (in_tx, in_rx) = mpsc::channel(16);
    let (out_tx, mut out_rx) = mpsc::channel(16);
    let srv = tokio::spawn(serve_tunnel_loop(
        engine,
        ctx,
        in_rx,
        out_tx,
        Arc::new(DummyResolver),
        Arc::new(BTreeSet::new()),
    ));

    // Send Open for a different session_id -> server must immediately reject with Error frame.
    let other_session = SessionId::new();
    in_tx
        .send(TunnelFrame {
            stream_id: 7,
            session_id: other_session.to_string(),
            kind: TunnelFrameKind::Open,
            protocol: TunnelProtocol::HttpConnect,
            target_host: "example.com".into(),
            target_port: 443,
            window_delta: 65536,
            error_message: String::new(),
            payload: Vec::new(),
        })
        .await
        .unwrap();

    let reply = out_rx.recv().await.unwrap();
    assert_eq!(reply.stream_id, 7);
    assert_eq!(reply.kind, TunnelFrameKind::Error);
    assert!(reply.error_message.contains("session_id mismatch"));

    drop(in_tx);
    srv.await.unwrap().unwrap();
}

#[tokio::test]
async fn mux_stream_transfers_over_512kib_without_deadlock_and_handles_fin() {
    use std::sync::atomic::{AtomicBool, AtomicI64};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::Notify;

    use super::mux::{INITIAL_STREAM_WINDOW, MuxStreamEntry, TunnelStreamIo};

    let (out_tx, mut out_rx) = mpsc::channel(32);
    let (data_tx, data_rx) = mpsc::channel(32);
    let send_window = Arc::new(AtomicI64::new(i64::from(INITIAL_STREAM_WINDOW)));
    let window_notify = Arc::new(Notify::new());
    let peer_closed = Arc::new(AtomicBool::new(false));
    let entry = MuxStreamEntry {
        session_id: "s1".into(),
        data_tx: Some(data_tx),
        send_window: Arc::clone(&send_window),
        window_notify: Arc::clone(&window_notify),
        peer_closed: Arc::clone(&peer_closed),
    };
    let mut stream = TunnelStreamIo::new(
        1,
        "s1".into(),
        TunnelProtocol::TcpTunnel,
        out_tx,
        data_rx,
        send_window,
        window_notify,
        peer_closed,
    );

    // Peer task drains frames, replenishes window credits, and confirms Fin on shutdown.
    let peer = tokio::spawn(async move {
        let mut received = 0usize;
        let mut saw_fin = false;
        while let Some(frame) = out_rx.recv().await {
            match frame.kind {
                TunnelFrameKind::Data => {
                    received += frame.payload.len();
                    entry.add_send_window(u32::try_from(frame.payload.len()).unwrap_or(u32::MAX));
                }
                TunnelFrameKind::Fin => {
                    saw_fin = true;
                    // Send a reply after client half-close to verify full duplex.
                    if let Some(tx) = &entry.data_tx {
                        let _ = tx.send(b"ack-after-fin".to_vec()).await;
                    }
                    break;
                }
                _ => {}
            }
        }
        (received, saw_fin)
    });

    // Write 640 KiB (> 512 KiB initial window) and half-close.
    let payload = vec![0x42_u8; 640 * 1024];
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        stream.write_all(&payload).await.unwrap();
        stream.shutdown().await.unwrap();
        let mut reply = [0_u8; 13];
        stream.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"ack-after-fin");
    })
    .await
    .expect("mux stream must not deadlock past 512 KiB");

    let (received, saw_fin) = peer.await.unwrap();
    assert_eq!(received, 640 * 1024);
    assert!(saw_fin);
}
