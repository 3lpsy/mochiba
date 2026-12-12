use super::HttpLifecycle;
use axum::Router;
use hyper_util::{rt::TokioIo, server::conn::auto::Builder, service::TowerToHyperService};
use mochiba_errors::ServerError;
use std::time::Duration;
use tokio::{net::TcpListener, sync::watch};
use tokio_util::sync::CancellationToken;

pub async fn serve_http(
    listener: TcpListener,
    app: Router,
    lifecycle: HttpLifecycle,
    shutdown: watch::Receiver<bool>,
) -> Result<(), ServerError> {
    run(
        listener,
        app,
        lifecycle,
        shutdown,
        Duration::from_secs(5),
        Duration::from_secs(2),
    )
    .await
}

pub(super) async fn run(
    mut listener: TcpListener,
    app: Router,
    lifecycle: HttpLifecycle,
    mut shutdown: watch::Receiver<bool>,
    drain_limit: Duration,
    cancellation_limit: Duration,
) -> Result<(), ServerError> {
    let drain = CancellationToken::new();
    loop {
        if *shutdown.borrow() {
            break;
        }
        tokio::select! {
            biased;
            _=shutdown.changed()=>break,
            (stream, peer) = axum::serve::Listener::accept(&mut listener) => {
                let router = app.clone().layer(axum::Extension(axum::extract::ConnectInfo(peer)));
                let executor = lifecycle.clone();
                let stopping = drain.clone();
                lifecycle.spawn(async move {
                    let mut builder=Builder::new(executor);
                    builder.http2().enable_connect_protocol();
                    let connection=builder.serve_connection_with_upgrades(TokioIo::new(stream),TowerToHyperService::new(router));
                    tokio::pin!(connection);
                    tokio::select! {
                        result=&mut connection=>{let _=result;},
                        ()=stopping.cancelled()=>{
                            connection.as_mut().graceful_shutdown(); let _=connection.await;
                        }
                    }
                })?;
            }
        }
    }
    drop(listener);
    drop(app);
    lifecycle.begin_drain();
    drain.cancel();
    if tokio::time::timeout(drain_limit, lifecycle.wait())
        .await
        .is_err()
    {
        tracing::warn!(target: "gatehouse_server::network::serve",
            unfinished_scopes = lifecycle.pending(),
            "HTTP shutdown drain deadline reached"
        );
    }
    lifecycle.cancel();
    tokio::time::timeout(cancellation_limit, lifecycle.wait())
        .await
        .map_err(|_| {
            tracing::error!(target: "gatehouse_server::network::serve",
                unfinished_scopes = lifecycle.pending(),
                "HTTP cancellation deadline reached"
            );
            ServerError::Unavailable
        })?;
    Ok(())
}
