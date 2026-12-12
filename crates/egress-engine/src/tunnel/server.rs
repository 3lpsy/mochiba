use std::collections::{BTreeSet, HashMap};
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64};

use tokio::sync::{Mutex, Notify, mpsc};
use tokio_util::sync::CancellationToken;

use super::mux::{
    INITIAL_STREAM_WINDOW, MAX_CONCURRENT_STREAMS, MAX_STREAM_WINDOW, MuxStreamEntry,
    PER_STREAM_QUEUE_CAPACITY, TunnelStreamIo,
};
use super::server_dispatch::dispatch_stream;
use crate::resolver::{EgressResolver, SystemEgressResolver};
use crate::{EgressEngine, EgressError, EgressSessionContext, TunnelFrame, TunnelFrameKind};

/// Serves multiplexed Tier 2 egress tunnel frames with strict immutable per-stream session binding.
pub async fn serve_tunnel_loop(
    engine: Arc<EgressEngine>,
    context: Arc<EgressSessionContext>,
    incoming: mpsc::Receiver<TunnelFrame>,
    outgoing: mpsc::Sender<TunnelFrame>,
    resolver: Arc<dyn EgressResolver>,
    host_ips: Arc<BTreeSet<IpAddr>>,
) -> Result<(), EgressError> {
    serve_tunnel_inner(
        engine,
        context,
        incoming,
        outgoing,
        resolver,
        Some(host_ips),
        None,
    )
    .await
}

/// Default resolver entry point used by `serve_egress_tunnel` (reads fresh 5s-cached host IPs).
pub async fn serve_tunnel_default(
    engine: Arc<EgressEngine>,
    context: Arc<EgressSessionContext>,
    incoming: mpsc::Receiver<TunnelFrame>,
    outgoing: mpsc::Sender<TunnelFrame>,
) -> Result<(), EgressError> {
    let sys = Arc::new(SystemEgressResolver::new());
    let _ = sys.host_interface_ips()?;
    serve_tunnel_inner(
        engine,
        context,
        incoming,
        outgoing,
        Arc::clone(&sys) as Arc<dyn EgressResolver>,
        None,
        Some(sys),
    )
    .await
}

#[allow(clippy::too_many_lines)]
async fn serve_tunnel_inner(
    engine: Arc<EgressEngine>,
    context: Arc<EgressSessionContext>,
    mut incoming: mpsc::Receiver<TunnelFrame>,
    outgoing: mpsc::Sender<TunnelFrame>,
    resolver: Arc<dyn EgressResolver>,
    fixed_host_ips: Option<Arc<BTreeSet<IpAddr>>>,
    sys_resolver: Option<Arc<SystemEgressResolver>>,
) -> Result<(), EgressError> {
    let expected_session_id = context.session_id.to_string();
    let streams: Arc<Mutex<HashMap<u64, MuxStreamEntry>>> = Arc::new(Mutex::new(HashMap::new()));
    let cancel = CancellationToken::new();

    while let Some(mut frame) = incoming.recv().await {
        if frame.session_id != expected_session_id {
            try_send_error(&outgoing, &frame, "session_id mismatch on egress tunnel");
            if let Some(mut entry) = streams.lock().await.remove(&frame.stream_id) {
                entry.mark_peer_closed();
            }
            continue;
        }

        match frame.kind {
            TunnelFrameKind::Open => {
                let mut map = streams.lock().await;
                if frame.stream_id == 0 || map.contains_key(&frame.stream_id) {
                    drop(map);
                    try_send_error(&outgoing, &frame, "duplicate or zero stream_id on Open");
                    continue;
                }
                if map.len() >= MAX_CONCURRENT_STREAMS {
                    drop(map);
                    try_send_error(&outgoing, &frame, "max concurrent streams exceeded");
                    continue;
                }
                let host_ips = match (&fixed_host_ips, &sys_resolver) {
                    (Some(ips), _) => Arc::clone(ips),
                    (None, Some(sys)) => match sys.host_interface_ips() {
                        Ok(ips) => Arc::new(ips),
                        Err(err) => {
                            drop(map);
                            try_send_error(&outgoing, &frame, &err.to_string());
                            continue;
                        }
                    },
                    (None, None) => Arc::new(BTreeSet::new()),
                };
                let (data_tx, data_rx) = mpsc::channel(PER_STREAM_QUEUE_CAPACITY);
                let init_win = if frame.window_delta > 0 {
                    i64::from(frame.window_delta).min(MAX_STREAM_WINDOW)
                } else {
                    i64::from(INITIAL_STREAM_WINDOW)
                };
                let send_window = Arc::new(AtomicI64::new(init_win));
                let window_notify = Arc::new(Notify::new());
                let peer_closed = Arc::new(AtomicBool::new(false));
                map.insert(
                    frame.stream_id,
                    MuxStreamEntry {
                        session_id: expected_session_id.clone(),
                        data_tx: Some(data_tx),
                        send_window: Arc::clone(&send_window),
                        window_notify: Arc::clone(&window_notify),
                        peer_closed: Arc::clone(&peer_closed),
                    },
                );
                drop(map);

                let stream_io = TunnelStreamIo::new(
                    frame.stream_id,
                    expected_session_id.clone(),
                    frame.protocol,
                    outgoing.clone(),
                    data_rx,
                    send_window,
                    window_notify,
                    peer_closed,
                );
                let (engine_c, ctx_c, resolver_c, streams_c, out_c, task_cancel) = (
                    Arc::clone(&engine),
                    Arc::clone(&context),
                    Arc::clone(&resolver),
                    Arc::clone(&streams),
                    outgoing.clone(),
                    cancel.clone(),
                );
                let sid = frame.stream_id;
                let proto = frame.protocol;
                let target_host = std::mem::take(&mut frame.target_host);
                let target_port = frame.target_port;
                let sess_str = expected_session_id.clone();

                tokio::spawn(async move {
                    let result = tokio::select! {
                        () = task_cancel.cancelled() => Ok(()),
                        res = dispatch_stream(
                            stream_io,
                            proto,
                            &target_host,
                            target_port,
                            engine_c,
                            ctx_c,
                            resolver_c,
                            host_ips,
                        ) => res,
                    };
                    if let Some(mut entry) = streams_c.lock().await.remove(&sid) {
                        entry.mark_peer_closed();
                    }
                    if let Err(err) = result {
                        let _ = out_c.try_send(TunnelFrame {
                            stream_id: sid,
                            session_id: sess_str,
                            kind: TunnelFrameKind::Error,
                            protocol: proto,
                            target_host: String::new(),
                            target_port: 0,
                            window_delta: 0,
                            error_message: err.to_string(),
                            payload: Vec::new(),
                        });
                    }
                });
            }
            TunnelFrameKind::Data => {
                let mut map = streams.lock().await;
                let state = match map.get(&frame.stream_id) {
                    Some(entry) if entry.session_id == frame.session_id => match &entry.data_tx {
                        Some(tx) => match tx.try_send(std::mem::take(&mut frame.payload)) {
                            Ok(()) => Ok(()),
                            Err(_) => Err("stream receive queue full"),
                        },
                        None => Err("data received after stream Fin"),
                    },
                    _ => Err("unknown or mismatched stream_id"),
                };
                if let Err(msg) = state {
                    if let Some(mut entry) = map.remove(&frame.stream_id) {
                        entry.mark_peer_closed();
                    }
                    drop(map);
                    try_send_error(&outgoing, &frame, msg);
                }
            }
            TunnelFrameKind::WindowUpdate => {
                let map = streams.lock().await;
                if let Some(entry) = map.get(&frame.stream_id) {
                    if entry.session_id == frame.session_id {
                        entry.add_send_window(frame.window_delta);
                    }
                } else {
                    drop(map);
                    try_send_error(&outgoing, &frame, "unknown stream_id on WindowUpdate");
                }
            }
            TunnelFrameKind::Fin => {
                let mut map = streams.lock().await;
                if let Some(entry) = map.get_mut(&frame.stream_id) {
                    entry.data_tx = None;
                }
            }
            TunnelFrameKind::Close | TunnelFrameKind::Error => {
                if let Some(mut entry) = streams.lock().await.remove(&frame.stream_id) {
                    entry.mark_peer_closed();
                }
            }
        }
    }

    cancel.cancel();
    let mut map = streams.lock().await;
    for (_, mut entry) in map.drain() {
        entry.mark_peer_closed();
    }
    Ok(())
}

fn try_send_error(outgoing: &mpsc::Sender<TunnelFrame>, frame: &TunnelFrame, msg: &str) {
    let _ = outgoing.try_send(TunnelFrame {
        stream_id: frame.stream_id,
        session_id: frame.session_id.clone(),
        kind: TunnelFrameKind::Error,
        protocol: frame.protocol,
        target_host: String::new(),
        target_port: 0,
        window_delta: 0,
        error_message: msg.to_owned(),
        payload: Vec::new(),
    });
}
