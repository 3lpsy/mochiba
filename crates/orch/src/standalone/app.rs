use std::path::{Path, PathBuf};
use std::time::Duration;

use gatehouse_wire::{ExecutionTarget, HarnessKind, SessionIdentity};
use orch_config::{BackendSelection, OrchestratorConfig};
use orch_driver::ProbeRequest;
use serde_json::json;

use super::session::run_session;
use crate::{
    OrchestratorError, build_and_verify_execution_backend, build_driver_registry,
    build_execution_backend, build_runtime_report, build_session_manager_with_backend,
};
use gatehouse_cli::{IdentityArgs, OrchestratorArgs, OrchestratorCommand, ProbeArgs};

pub async fn run_standalone(cli: OrchestratorArgs) -> Result<(), OrchestratorError> {
    let config = OrchestratorConfig::resolve(&cli.config)?;
    match cli.command {
        OrchestratorCommand::DevWorker(_) => Err(input_error(
            "development worker must run through gatehouse orch dev-worker",
        )),
        OrchestratorCommand::Enroll(args) => super::enroll::run_enroll(args).await,
        OrchestratorCommand::Daemon(args) => super::daemon::run_daemon(&config, args).await,
        OrchestratorCommand::Config => print_config(&config),
        OrchestratorCommand::Capabilities => {
            let backend = build_and_verify_execution_backend(&config).await?;
            let mut capabilities = backend.capabilities();
            capabilities.extend(config.network_capabilities());
            let runtime_report = build_runtime_report(&config, &capabilities);
            println!(
                "{}",
                serde_json::to_string(&json!({
                    "runtime": format!("{:?}", backend.kind()).to_lowercase(),
                    "capabilities": capabilities,
                    "runtime_report": runtime_report,
                    "is_simulated": false,
                }))?
            );
            Ok(())
        }
        OrchestratorCommand::Probe(args) => probe(&config, &args).await,
        OrchestratorCommand::Run(args) => {
            let workspace = absolute_workspace(args.workspace.as_deref())?;
            let execution = execution_target(
                &config,
                args.harness,
                args.acp_agent.as_deref(),
                &args.identity,
            )?;
            let profile_id = gatehouse_wire::ProfileId::new();
            let backend = build_and_verify_execution_backend(&config).await?;
            let drivers = build_driver_registry(&config)?;
            let manager =
                build_session_manager_with_backend(&config, profile_id, drivers, backend)?;
            run_session(&manager, profile_id, workspace, execution, args).await
        }
    }
}

async fn probe(config: &OrchestratorConfig, args: &ProbeArgs) -> Result<(), OrchestratorError> {
    let backend = build_execution_backend(config)?;
    let probe_request = ProbeRequest {
        timeout: Duration::from_millis(args.timeout_ms),
        execution: execution_target(
            config,
            args.harness,
            args.acp_agent.as_deref(),
            &args.identity,
        )?,
    };
    let report = if args.harness == HarnessKind::Acp
        && let Some(agent_id) = args.acp_agent.as_deref()
    {
        let agents = config
            .acp
            .enabled_agents()
            .map(|agent| {
                (
                    agent.id.clone(),
                    orch_acp::AcpAgentSpec {
                        id: agent.id.clone(),
                        label: agent.label.clone(),
                        executable: agent.executable.clone(),
                        args: agent.args.clone(),
                        startup_timeout: agent.startup_timeout,
                        add_dir_flag: agent.add_dir_flag.clone(),
                    },
                )
            })
            .collect();
        let driver = orch_acp::AcpDriver::new(orch_acp::AcpDriverConfig {
            agents,
            termination_grace: config.shutdown_grace,
        })?;
        driver.probe_agent(agent_id, backend, probe_request).await?
    } else {
        let drivers = build_driver_registry(config)?;
        let driver = drivers.get(args.harness)?;
        driver.probe(backend, probe_request).await?
    };
    println!(
        "{}",
        serde_json::to_string(&json!({
            "harness": report.harness.to_string(),
            "executable": report.executable,
            "version": report.version,
            "capabilities": {
                "resume": report.capabilities.is_resume_supported,
                "steering": report.capabilities.is_steering_supported,
                "resize": report.capabilities.is_resize_supported,
                "models": report.capabilities.models,
            },
            "warnings": report.warnings,
        }))?
    );
    Ok(())
}

fn print_config(config: &OrchestratorConfig) -> Result<(), OrchestratorError> {
    let enabled = config
        .harnesses
        .enabled_harnesses(&config.acp)
        .into_iter()
        .map(|kind| kind.to_string())
        .collect::<Vec<_>>();
    println!(
        "{}",
        serde_json::to_string(&json!({
            "backend": match config.backend {
                BackendSelection::Firemage => "firemage",
                BackendSelection::Firecracker => "firecracker",
                BackendSelection::Local => "local",
                BackendSelection::Docker => "docker",
                BackendSelection::Podman => "podman",
                BackendSelection::Kubernetes => "kubernetes",
                BackendSelection::Libvirt => "libvirt",
                BackendSelection::Bwrap => "bwrap",
            },
            "data_dir": config.data_dir,
            "session_home_root": config.session_home_root,
            "workspace_roots": config.allowed_workspace_roots,
            "max_sessions": config.max_sessions,
            "enabled_harnesses": enabled,
            "acp_agents": config.acp.descriptors(),
        }))?
    );
    Ok(())
}

#[allow(clippy::too_many_lines)]
pub(super) fn execution_target(
    config: &OrchestratorConfig,
    harness: HarnessKind,
    acp_agent_id: Option<&str>,
    identity: &IdentityArgs,
) -> Result<ExecutionTarget, OrchestratorError> {
    match config.backend {
        BackendSelection::Firemage
            if identity.uid.is_none()
                && identity.gid.is_none()
                && identity.supplementary_groups.is_empty() =>
        {
            Ok(ExecutionTarget::Firemage)
        }
        BackendSelection::Firemage => Err(OrchestratorError::Standalone(
            "Firemage uses the enrolled guest identity".into(),
        )),
        BackendSelection::Bwrap
            if identity.uid.is_none()
                && identity.gid.is_none()
                && identity.supplementary_groups.is_empty() =>
        {
            Ok(ExecutionTarget::Bwrap)
        }
        BackendSelection::Bwrap => Err(input_error(
            "UID, GID, and supplementary groups are not supported by the bubblewrap backend",
        )),
        BackendSelection::Firecracker => {
            if !identity.supplementary_groups.is_empty() {
                return Err(input_error(
                    "supplementary groups are not supported by the Firecracker backend",
                ));
            }
            let image = config
                .harnesses
                .image_for_target(harness, acp_agent_id, config)
                .map(str::to_owned);
            let uid = identity.uid.unwrap_or(config.firecracker.uid);
            let gid = identity.gid.unwrap_or(config.firecracker.gid);
            Ok(ExecutionTarget::Firecracker { image, uid, gid })
        }
        BackendSelection::Local => Ok(ExecutionTarget::Local {
            identity: match (identity.uid, identity.gid) {
                (Some(uid), Some(gid)) => SessionIdentity::Unix {
                    uid,
                    gid,
                    supplementary_groups: identity.supplementary_groups.clone(),
                },
                (None, None) if identity.supplementary_groups.is_empty() => SessionIdentity::Daemon,
                _ => return Err(input_error("UID and GID must be provided together")),
            },
        }),
        BackendSelection::Libvirt => {
            if !identity.supplementary_groups.is_empty() {
                return Err(input_error(
                    "supplementary groups are not supported by the libvirt backend",
                ));
            }
            let image = config
                .harnesses
                .image_for_target(harness, acp_agent_id, config)
                .map(str::to_owned);
            let uid = identity.uid.unwrap_or(config.libvirt.uid);
            let gid = identity.gid.unwrap_or(config.libvirt.gid);
            Ok(ExecutionTarget::Libvirt { image, uid, gid })
        }
        BackendSelection::Docker | BackendSelection::Podman => {
            if !identity.supplementary_groups.is_empty() {
                return Err(input_error(
                    "supplementary groups are not supported by the Docker backend",
                ));
            }
            let image = config
                .harnesses
                .image_for_target(harness, acp_agent_id, config)
                .ok_or_else(|| input_error("the selected harness has no Docker image"))?;
            let uid = identity.uid.unwrap_or(config.container().uid);
            let gid = identity.gid.unwrap_or(config.container().gid);
            Ok(if config.backend == BackendSelection::Podman {
                ExecutionTarget::Podman {
                    image: image.to_owned(),
                    uid,
                    gid,
                }
            } else {
                ExecutionTarget::Docker {
                    image: image.to_owned(),
                    uid,
                    gid,
                }
            })
        }
        BackendSelection::Kubernetes => {
            if !identity.supplementary_groups.is_empty() {
                return Err(input_error(
                    "supplementary groups are not supported by standalone Kubernetes launches",
                ));
            }
            let image = config
                .harnesses
                .image_for_target(harness, acp_agent_id, config)
                .ok_or_else(|| input_error("the selected harness has no Kubernetes image"))?;
            let uid = identity.uid.unwrap_or(config.kubernetes.uid);
            let gid = identity.gid.unwrap_or(config.kubernetes.gid);
            Ok(ExecutionTarget::Kubernetes {
                image: image.to_owned(),
                uid,
                gid,
            })
        }
    }
}

fn absolute_workspace(workspace: Option<&Path>) -> Result<PathBuf, OrchestratorError> {
    let current = std::env::current_dir()
        .map_err(|error| input_error(format!("could not read the current directory: {error}")))?;
    Ok(match workspace {
        Some(path) if path.is_absolute() => path.to_path_buf(),
        Some(path) => current.join(path),
        None => current,
    })
}

fn input_error(message: impl Into<String>) -> OrchestratorError {
    OrchestratorError::Standalone(message.into())
}
