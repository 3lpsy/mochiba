use super::{
    config::{DevArgs, Error},
    setup, tls,
};
use mochiba_notification_delivery::NotificationWorker as _;
use mochiba_workers::WorkerReconcile as _;
use std::{path::Path, time::Duration};
use tokio::task::JoinSet;

pub(crate) async fn run(args: DevArgs, is_tracing_enabled: bool) -> Result<(), Error> {
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let directory = std::path::absolute(&args.data_dir)?;
    let workspace = std::path::absolute(&args.workspace)?;
    let public = std::path::absolute(&args.public_dir)?;
    let (username, password) = development_account()?;
    let (server, admin, state) =
        setup::initialize(&directory, &workspace, &username, password.expose_secret()).await?;
    let mut server = configure_server(server, &args, &directory).await?;
    server.is_tracing_enabled = is_tracing_enabled;
    let editor_router = mochiba_router::editor_router(server.clone())?;
    let editor_listener = tokio::net::TcpListener::bind(args.editor_address).await?;
    let preview_router = mochiba_router::preview_router(server.clone())?;
    let preview_listener = tokio::net::TcpListener::bind(args.preview_address).await?;
    let router = mochiba_router::router_with_public(server.clone(), &public)?;
    let tls = tls::certificate(&directory, args.remote_worker_dir.is_some())?;
    let grpc = tokio::net::TcpListener::bind(args.grpc_address).await?;
    let grpc_port = grpc.local_addr()?.port();
    let endpoint = format!("https://localhost:{grpc_port}");
    let http = tokio::net::TcpListener::bind(args.address).await?;
    let reserved_ports = [
        http.local_addr()?.port(),
        editor_listener.local_addr()?.port(),
        preview_listener.local_addr()?.port(),
        grpc_port,
    ];
    let configuration = tls.configuration(server.authority.ca_certificate_pem());
    let (stop, shutdown) = tokio::sync::watch::channel(false);
    let http_lifecycle = server.http_lifecycle();
    let mut tasks: JoinSet<Result<(), Error>> = JoinSet::new();
    serve_http(
        &mut tasks,
        editor_listener,
        editor_router,
        http_lifecycle.clone(),
        shutdown.clone(),
    );
    serve_http(
        &mut tasks,
        preview_listener,
        preview_router,
        http_lifecycle.clone(),
        shutdown.clone(),
    );
    let workers = server.clone();
    let worker_stop = shutdown.clone();
    tasks.spawn(async move {
        gatehouse_server::run_background(&workers, worker_stop).await?;
        Ok(())
    });
    let gateway = mochiba_gateway::Gateway(server.clone());
    serve_grpc(&mut tasks, grpc, gateway, configuration, shutdown.clone());
    serve_http(
        &mut tasks,
        http,
        router,
        http_lifecycle.clone(),
        shutdown.clone(),
    );
    let setup = setup_dev_worker(
        &server,
        &admin,
        &state,
        &directory,
        &workspace,
        &args,
        endpoint,
        &tls.certificate,
        &reserved_ports,
        &mut tasks,
        shutdown,
    )
    .await;
    println!("Development UI: {}", args.browser_origin);
    tracing::info!(http = %args.address, grpc = %args.grpc_address, browser_origin = %args.browser_origin, "development server listening");
    let result = if let Err(error) = setup {
        Err(error)
    } else {
        tokio::select! {
            _=interrupt.recv()=>Ok(()),
            _=terminate.recv()=>Ok(()),
            result=tasks.join_next()=>match result {
                Some(Ok(result))=>result, _=>Err("development service task failed".into()),
            },
        }
    };
    let _ = stop.send(true);
    let drained = drain_services(&mut tasks, &http_lifecycle).await;
    result.and(drained)
}

#[allow(clippy::too_many_arguments)]
async fn setup_dev_worker(
    server: &mochiba_state::Gatehouse,
    admin: &mochiba_state::Principal,
    state: &setup::Setup,
    directory: &Path,
    workspace: &Path,
    args: &DevArgs,
    endpoint: String,
    certificate: &str,
    reserved_ports: &[u16],
    tasks: &mut JoinSet<Result<(), Error>>,
    shutdown: tokio::sync::watch::Receiver<bool>,
) -> Result<(), Error> {
    if let Some(bootstrap) = &args.remote_worker_dir {
        super::remote::publish(
            server,
            admin,
            state,
            bootstrap,
            args.worker_endpoint
                .clone()
                .ok_or("remote worker endpoint missing")?,
            certificate.to_owned(),
            reserved_ports,
        )
        .await?;
        return Ok(());
    }
    let (worker, identity) = super::worker::worker(
        server,
        admin,
        state,
        directory,
        workspace,
        endpoint,
        certificate.to_owned(),
        reserved_ports,
    )
    .await?;
    let renewal_stop = shutdown.clone();
    tasks.spawn(async move {
        identity.renew_until_shutdown(renewal_stop).await?;
        Ok(())
    });
    tasks.spawn(async move {
        worker.run(shutdown).await?;
        Ok(())
    });
    Ok(())
}

async fn drain_services(
    tasks: &mut JoinSet<Result<(), Error>>,
    http_lifecycle: &mochiba_http_lifecycle::HttpLifecycle,
) -> Result<(), Error> {
    let drained = tokio::time::timeout(Duration::from_secs(10), async {
        let mut failure = None;
        while let Some(task) = tasks.join_next().await {
            let result = task.unwrap_or_else(|_| Err("development service task failed".into()));
            if let Err(error) = result {
                failure.get_or_insert(error);
            }
        }
        failure.map_or(Ok::<_, Error>(()), Err)
    })
    .await
    .map_err(|_| -> Error { "development shutdown deadline reached".into() })
    .and_then(|result| result);
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    let disposed = http_lifecycle.ensure_stopped().await.map_err(Error::from);
    drained.and(disposed)
}

fn serve_grpc(
    tasks: &mut JoinSet<Result<(), Error>>,
    listener: tokio::net::TcpListener,
    gateway: mochiba_gateway::Gateway,
    configuration: tonic::transport::ServerTlsConfig,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    tasks.spawn(async move {
        tonic::transport::Server::builder()
            .tls_config(configuration)?
            .add_service(gateway)
            .serve_with_incoming_shutdown(
                tokio_stream::wrappers::TcpListenerStream::new(listener),
                async move {
                    let _ = shutdown.changed().await;
                },
            )
            .await?;
        Ok(())
    });
}

fn serve_http(
    tasks: &mut JoinSet<Result<(), Error>>,
    listener: tokio::net::TcpListener,
    router: axum::Router,
    lifecycle: mochiba_http_lifecycle::HttpLifecycle,
    shutdown: tokio::sync::watch::Receiver<bool>,
) {
    tasks.spawn(async move {
        mochiba_http_lifecycle::serve_http(listener, router, lifecycle, shutdown).await?;
        Ok(())
    });
}

fn development_account() -> Result<(String, orch_runtime::SecretString), Error> {
    let username = std::env::var("GATEHOUSE_DEV_USERNAME").unwrap_or_else(|_| "admin".into());
    let password = orch_runtime::SecretString::new(
        std::env::var("GATEHOUSE_DEV_PASSWORD")
            .map_err(|_| "GATEHOUSE_DEV_PASSWORD must be set to initialize development login")?,
    );
    Ok((username, password))
}

async fn configure_server(
    server: mochiba_state::Gatehouse,
    args: &DevArgs,
    directory: &Path,
) -> Result<mochiba_state::Gatehouse, Error> {
    let mut server = server
        .with_browser_origin(&args.browser_origin)?
        .with_web_push_dir(directory)?
        .with_editor_origin(&args.editor_origin)?
        .with_preview_origin(&args.preview_origin)?;
    if let Some(path) = args.worker_templates.as_deref() {
        server.configure_worker_templates(path).await?;
    }
    Ok(server)
}
