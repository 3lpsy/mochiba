mod dev;
use clap::Parser;
use gatehouse_cli::{Cli, Command, OrchestratorCommand, ServerCommand};

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let command = Cli::parse().command;
    if let Command::BwrapNetBridge(args) = command {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let code = match runtime.block_on(orch_bwrap::run_bwrap_net_bridge(
            orch_bwrap::NetBridgeConfig {
                outbound: args.outbound,
                inbound: args.inbound,
                command: args.command,
            },
        )) {
            Ok(code) => code,
            Err(error) => {
                eprintln!("bwrap-net-bridge: {error}");
                1
            }
        };
        std::process::exit(code);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async_main(command))
}

async fn async_main(command: Command) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let is_service = is_service(&command);
    let console = if is_service {
        gatehouse_logging::Console::Stdout
    } else {
        gatehouse_logging::Console::Stderr
    };
    if matches!(&command, Command::Orchestrator(_)) {
        orch_logging::init(console)?;
    } else if !matches!(&command, Command::Api(_)) {
        gatehouse_logging::init(gatehouse_logging::Config {
            console,
            ..gatehouse_logging::Config::from_env("GATEHOUSE")?
        })?;
    }
    let telemetry = is_service.then_some(match &command {
        Command::Server { .. } => ("GATEHOUSE", "gatehouse"),
        _ => ("ORCH", "gatehouse-orchestrator"),
    });
    let mut telemetry = telemetry
        .map(|(prefix, service)| {
            gatehouse_logging::SlowThresholds::from_env(prefix)?.apply();
            let settings = gatehouse_telemetry::TracingSettings::from_env(prefix, service)?;
            tracing::info!(tracing = %settings.describe(), "telemetry configured");
            gatehouse_telemetry::TracingRuntime::new(
                &settings,
                env!("CARGO_PKG_VERSION"),
                option_env!("GATEHOUSE_SOURCE_REVISION")
                    .or(option_env!("FORGE_CI_SOURCE_REVISION")),
            )
            .map_err(Into::into)
        })
        .transpose()
        .map_err(|error: Box<dyn std::error::Error + Send + Sync>| error)?;
    let is_tracing_enabled = telemetry
        .as_ref()
        .is_some_and(gatehouse_telemetry::TracingRuntime::is_enabled);
    let result = Box::pin(run(command, is_tracing_enabled))
        .await
        .inspect_err(|error| tracing::error!(%error, "process failed"));
    if let Some(runtime) = &mut telemetry {
        runtime.shutdown();
    }
    result
}
async fn run(
    command: Command,
    is_tracing_enabled: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    match command {
        Command::Server {
            command: ServerCommand::Dev(args),
        } => dev::run(*args, is_tracing_enabled).await?,
        Command::Api(args) => gatehouse_api::run(*args).await?,
        Command::McpBridge(args) => run_mcp_bridge(args).await?,
        Command::BwrapNetBridge(_) => unreachable!("handled before logging initialization"),
        Command::NewId => println!("{}", gatehouse_wire::RequestId::new()),
        Command::Orchestrator(args) => match args.command {
            OrchestratorCommand::DevWorker(worker) => dev::run_worker(worker).await?,
            _ => Box::pin(gatehouse_orch::run_standalone(*args)).await?,
        },
        Command::Server {
            command: ServerCommand::Run(args),
        } => {
            gatehouse_server::serve(gatehouse_server::ServerConfig {
                worker_templates: args.worker_templates,
                seed_file: args.seed_file.map(std::path::absolute).transpose()?,
                public_dir: args.public_dir.map(std::path::absolute).transpose()?,
                browser_origin: args.browser_origin,
                editor_address: args.editor_address,
                editor_origin: args.editor_origin,
                preview_address: args.preview_address,
                preview_origin: args.preview_origin,
                database_url: read_text(&args.database_url_file)?.trim().into(),
                is_wal_enabled: args.db_wal,
                backup_interval_secs: args.backup_enabled.then_some(args.backup_interval_secs),
                data_dir: std::path::absolute(args.data_dir)?,
                bootstrap_actor: args.bootstrap_actor.parse()?,
                bootstrap_token: read_text(&args.bootstrap_token_file)?.trim().into(),
                http_address: args.http_address,
                grpc_address: args.grpc_address,
                certificate_pem: read_text(&args.tls_certificate)?.into_bytes(),
                private_key_pem: read_text(&args.tls_private_key)?.into_bytes(),
                is_local_login_enabled: args.local_login,
                is_tracing_enabled,
                voice: gatehouse_server::VoiceServerConfig {
                    tts: mochiba_transcription::SpeechConfig::from_input(
                        mochiba_transcription::SpeechConfigInput {
                            url: args.voice.voice_tts_url,
                            allow_loopback: args.voice.voice_tts_allow_loopback,
                            token_file: args.voice.voice_tts_token_file,
                            model: args.voice.voice_tts_model,
                            default_voice: args.voice.voice_tts_default_voice,
                            voices: args.voice.voice_tts_voices,
                            format: args.voice.voice_tts_format,
                        },
                    )?,
                    is_conversation_mode_enabled: args.voice.voice_conversation_mode,
                },
                oidc: match (
                    args.oidc_issuer,
                    args.oidc_client_id,
                    args.oidc_redirect_url,
                ) {
                    (Some(issuer_url), Some(client_id), Some(redirect_url)) => {
                        Some(gatehouse_oidc::Config {
                            issuer_url,
                            client_id,
                            redirect_url,
                            client_secret: args
                                .oidc_client_secret_file
                                .as_deref()
                                .map(read_text)
                                .transpose()?
                                .map(|secret| orch_runtime::SecretString::new(secret.trim_end())),
                            ca_file: args.oidc_ca_file,
                        })
                    }
                    (None, None, None) => None,
                    _ => return Err("incomplete OIDC configuration".into()),
                },
            })
            .await?;
        }
    }
    Ok(())
}
async fn run_mcp_bridge(
    args: gatehouse_cli::McpBridgeArgs,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if args.raw_proxy {
        let token_env = args
            .token_env
            .ok_or("missing --token-env for --raw-proxy")?;
        orch_mcp::serve_raw_proxy_stdio(orch_mcp::RawProxyConfig {
            socket: args.socket,
            upstream_env: args.upstream_env,
            token_env,
        })
        .await?;
    } else if args.stdio_proxy {
        let config_env = args
            .config_env
            .ok_or("missing --config-env for --stdio-proxy")?;
        orch_mcp::serve_stdio_proxy(&config_env).await?;
    } else if args.http_proxy {
        let config_env = args
            .config_env
            .ok_or("missing --config-env for --http-proxy")?;
        orch_mcp::serve_http_proxy_stdio(&config_env).await?;
    } else {
        orch_mcp::serve_stdio(orch_mcp::StdioBridgeConfig {
            endpoint: args.endpoint,
            socket: args.socket,
            ca_file: args.ca_file,
            token_file: args.token_file,
        })
        .await?;
    }
    Ok(())
}

/// Servers, daemons and workers log to stdout and export traces. One-shot commands print their
/// output (JSONL events, JSON, IDs) on stdout, so their logs go to stderr.
fn is_service(command: &Command) -> bool {
    match command {
        Command::Server { .. } => true,
        Command::Orchestrator(args) => matches!(
            args.command,
            OrchestratorCommand::Daemon(_) | OrchestratorCommand::DevWorker(_)
        ),
        _ => false,
    }
}
fn read_text(path: &std::path::Path) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    use std::io::Read;
    let mut value = String::new();
    std::fs::File::open(path)?
        .take(65537)
        .read_to_string(&mut value)?;
    if value.len() > 65536 {
        return Err("configuration file too large".into());
    }
    Ok(value)
}
