use crate::config::{ServerConfig, configuration_fault};
use crate::start::{StartStep, settings};
use mochiba_accounts::ApiTokens;
use mochiba_state::{Gatehouse, ServerError};
use mochiba_workers::WorkerReconcile;
use std::{net::SocketAddr, sync::Arc};

/// HTTP stays on loopback behind a TLS ingress; machine traffic has its own TLS listener.
pub async fn serve(mut config: ServerConfig) -> Result<(), ServerError> {
    if let Some(fault) = configuration_fault(&config) {
        StartStep::Configuration.failed()(&fault);
        return Err(ServerError::Invalid);
    }
    let authority = Arc::new(
        gatehouse_identity::IdentityAuthority::load_or_create(
            config.data_dir.join("identity"),
            mochiba_state::now(),
        )
        .inspect_err(StartStep::IdentityAuthority.failed())
        .map_err(|_| ServerError::Unavailable)?,
    );
    let journal = if config.is_wal_enabled {
        gatehouse_store::SqliteJournal::Wal
    } else {
        gatehouse_store::SqliteJournal::Rollback
    };
    let store = gatehouse_store::Store::connect_with(&config.database_url, journal)
        .await
        .inspect_err(|error| StartStep::of_store(error).failed()(error))?;
    let backup = config
        .backup_interval_secs
        .map(|interval| mochiba_backup::Backup::new(store.clone(), &config.data_dir, interval))
        .transpose()
        .inspect_err(StartStep::Configuration.failed())
        .map_err(|_| ServerError::Invalid)?;
    let vault = gatehouse_vault::Vault::open(store.clone(), &config.data_dir.join("vault.key"))
        .await
        .inspect_err(StartStep::VaultKey.failed())
        .map_err(|_| ServerError::Unavailable)?;
    crate::reseal::reseal_credentials(&vault, &store, &config).await?;
    let mut server = settings(Gatehouse::new(store, authority.clone()), vault, &config)?;
    if let Some(path) = &config.worker_templates {
        server
            .configure_worker_templates(path)
            .await
            .inspect_err(StartStep::WorkerTemplates.failed())?;
    }
    server.is_local_login_enabled = config.is_local_login_enabled;
    server.is_tracing_enabled = config.is_tracing_enabled;
    if let Some(configuration) = config.oidc.take() {
        server = server.with_oidc(
            gatehouse_oidc::OidcProvider::discover(configuration)
                .await
                .inspect_err(StartStep::OidcDiscovery.failed())
                .map_err(|_| ServerError::Unavailable)?,
        );
    }
    server
        .bootstrap(config.bootstrap_actor, &config.bootstrap_token)
        .await
        .inspect_err(StartStep::Bootstrap.failed())?;
    if let Some(path) = &config.seed_file {
        let outcome = gatehouse_trace_context::operation_result(
            gatehouse_trace_context::Operation::StartupSeed,
            mochiba_seed::apply(&server, config.bootstrap_actor, path),
        )
        .await
        .inspect_err(StartStep::Seed.failed())
        .map_err(|_| ServerError::Invalid)?;
        tracing::info!(
            changed = outcome.changed,
            unchanged = outcome.unchanged,
            "seed file applied"
        );
    }
    serve_listeners(server, config, backup).await
}

async fn serve_listeners(
    server: Gatehouse,
    config: ServerConfig,
    backup: Option<mochiba_backup::Backup>,
) -> Result<(), ServerError> {
    let http = bind_listener(config.http_address, "http").await?;
    let grpc = bind_listener(config.grpc_address, "grpc").await?;
    tracing::info!(http = %config.http_address, grpc = %config.grpc_address, "server listening");
    let tls = tonic::transport::ServerTlsConfig::new()
        .identity(tonic::transport::Identity::from_pem(
            config.certificate_pem,
            config.private_key_pem,
        ))
        .client_ca_root(tonic::transport::Certificate::from_pem(
            server.authority.ca_certificate_pem(),
        ))
        .client_auth_optional(true);
    let gateway = tonic::transport::Server::builder()
        .tls_config(tls)
        .inspect_err(StartStep::MachineTls.failed())
        .map_err(|_| ServerError::Invalid)?
        .add_service(mochiba_gateway::Gateway(server.clone()));
    let (shutdown, receiver) = tokio::sync::watch::channel(false);
    let http_lifecycle = server.http_lifecycle();
    let editor = bind_optional_http(
        config.editor_address,
        "editor",
        mochiba_router::editor_router,
        &server,
    )
    .await?;
    let preview = bind_optional_http(
        config.preview_address,
        "preview",
        mochiba_router::preview_router,
        &server,
    )
    .await?;
    let mut tasks = tokio::task::JoinSet::new();
    let workers = server.clone();
    let worker_stop = receiver.clone();
    tasks.spawn(async move { crate::run_background(&workers, worker_stop).await });
    if let Some(backup) = backup {
        let stop = receiver.clone();
        tasks.spawn(async move {
            backup.run(stop).await;
            Ok(())
        });
    }
    let router = match config.public_dir {
        Some(path) => mochiba_router::router_with_public(server, &path)?,
        None => mochiba_router::router(server),
    };
    for (listener, extra_router) in [editor, preview].into_iter().flatten() {
        start_http(
            &mut tasks,
            listener,
            extra_router,
            http_lifecycle.clone(),
            receiver.clone(),
        );
    }
    start_http(
        &mut tasks,
        http,
        router,
        http_lifecycle.clone(),
        receiver.clone(),
    );
    let mut grpc_shutdown = receiver;
    tasks.spawn(async move {
        gateway
            .serve_with_incoming_shutdown(
                tokio_stream::wrappers::TcpListenerStream::new(grpc),
                async move {
                    let _ = grpc_shutdown.changed().await;
                },
            )
            .await
            .map_err(|_| ServerError::Unavailable)
    });
    let result = tokio::select! {
        result=tasks.join_next()=>match result { Some(Ok(result))=>result,_=>Err(ServerError::Unavailable) },
        ()=shutdown_signal()=>Ok(()),
    };
    let _ = shutdown.send(true);
    let drained = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let mut failure = None;
        while let Some(task) = tasks.join_next().await {
            if let Err(error) = task.unwrap_or(Err(ServerError::Unavailable)) {
                failure.get_or_insert(error);
            }
        }
        failure.map_or(Ok(()), Err)
    })
    .await
    .map_err(|_| ServerError::Unavailable)
    .and_then(|result| result);
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    let disposed = http_lifecycle.ensure_stopped().await;
    result.and(drained).and(disposed)
}

async fn bind_optional_http(
    address: Option<SocketAddr>,
    service: &'static str,
    build: fn(Gatehouse) -> Result<axum::Router, ServerError>,
    server: &Gatehouse,
) -> Result<Option<(tokio::net::TcpListener, axum::Router)>, ServerError> {
    let Some(address) = address else {
        return Ok(None);
    };
    let listener = bind_listener(address, service).await?;
    let router = build(server.clone())?;
    tracing::info!(address = %listener.local_addr().map_err(|_| ServerError::Unavailable)?, service, "listener ready");
    Ok(Some((listener, router)))
}

async fn bind_listener(
    address: SocketAddr,
    service: &'static str,
) -> Result<tokio::net::TcpListener, ServerError> {
    tokio::net::TcpListener::bind(address)
        .await
        .inspect_err(|error| tracing::error!(%address, service, %error, "listener bind failed"))
        .map_err(|_| ServerError::Unavailable)
}

fn start_http(
    tasks: &mut tokio::task::JoinSet<Result<(), ServerError>>,
    listener: tokio::net::TcpListener,
    router: axum::Router,
    lifecycle: mochiba_http_lifecycle::HttpLifecycle,
    shutdown: tokio::sync::watch::Receiver<bool>,
) {
    tasks.spawn(mochiba_http_lifecycle::serve_http(
        listener, router, lifecycle, shutdown,
    ));
}

async fn shutdown_signal() {
    #[cfg(unix)]
    if let Ok(mut terminate) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! { _=terminate.recv()=>{}, _=tokio::signal::ctrl_c()=>{} }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}
