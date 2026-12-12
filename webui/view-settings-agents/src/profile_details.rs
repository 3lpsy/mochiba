use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Profile};
use gatehouse_wire::{CredentialDeliveryMode, ExecutionTarget, NetworkAccess, SessionIdentity};
use mochiba_webui_settings_core::navigation::Route;

#[component]
pub(crate) fn ProfileDetails(
    profile: Profile,
    revision: u64,
    client: Client,
    is_admin: bool,
    onnavigate: EventHandler<Route>,
) -> Element {
    let catalogs_client = client.clone();
    let catalogs = use_resource(move || {
        let client = catalogs_client.clone();
        async move {
            Ok::<_, gatehouse_webui_api::ApiError>((
                client.skills().await?,
                client.credentials().await?,
                client.mcp_servers().await.unwrap_or_default(),
            ))
        }
    });
    let network_client = client.clone();
    let mut network_catalog = use_resource(move || {
        let api = network_client.clone();
        async move {
            Ok::<_, gatehouse_webui_api::ApiError>((
                api.network_policies().await?,
                api.tunnels().await?,
            ))
        }
    });
    let network_names = network_catalog.read_unchecked();
    let names = catalogs.read_unchecked();
    let execution = match &profile.execution {
        ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        } => "Local process · orchestrator user".to_owned(),
        ExecutionTarget::Firemage => "Firemage microVM".into(),
        ExecutionTarget::Firecracker { image, uid, gid } => match image {
            Some(image) => format!("Firecracker · {image}\nUser {uid} · Group {gid}"),
            None => format!("Firecracker · default image / BYO drive\nUser {uid} · Group {gid}"),
        },
        ExecutionTarget::Local { identity } => format!("Local process · {identity:?}"),
        ExecutionTarget::Docker { image, uid, gid } => {
            format!("Docker · {image}\nUser {uid} · Group {gid}")
        }
        ExecutionTarget::Podman { image, uid, gid } => {
            format!("Podman · {image}\nUser {uid} · Group {gid}")
        }
        ExecutionTarget::Kubernetes { image, uid, gid } => {
            format!("Kubernetes · {image}\nUser {uid} · Group {gid}")
        }
        ExecutionTarget::Libvirt { image, uid, gid } => match image {
            Some(image) => format!("libvirt / QEMU · {image}\nUser {uid} · Group {gid}"),
            None => format!("libvirt / QEMU · orchestrator base image\nUser {uid} · Group {gid}"),
        },
        ExecutionTarget::Bwrap => "Bubblewrap (bwrap) sandbox".into(),
    };
    let network = match &profile.runtime.network {
        NetworkAccess::Unrestricted => "Unrestricted".to_owned(),
        NetworkAccess::Disabled => "No network".to_owned(),
        NetworkAccess::Loopback => "Loopback only".to_owned(),
        NetworkAccess::Policy { id, revision } => {
            let policy = network_names
                .as_ref()
                .and_then(|v| v.as_ref().ok())
                .and_then(|(policies, _)| policies.iter().find(|row| row.value.id == *id));
            match policy {
                Some(row) => {
                    let mode = match row.value.mode {
                        gatehouse_wire::NetworkPolicyMode::DefaultDeny => "Default deny",
                        gatehouse_wire::NetworkPolicyMode::DefaultAllow => "Default allow",
                        gatehouse_wire::NetworkPolicyMode::Prompt => "Prompt user",
                    };
                    format!("{} · {mode} · revision {revision}", row.value.label)
                }
                None => format!("Unavailable policy · revision {revision}"),
            }
        }
    };
    let id = profile.id;
    let fields = vec![
        (
            "Status",
            if profile.enabled {
                "Enabled".to_owned()
            } else {
                "Disabled".to_owned()
            },
        ),
        (
            "Harnesses",
            profile
                .harnesses
                .iter()
                .map(mochiba_webui_settings_core::record_page::label)
                .collect::<Vec<_>>()
                .join(", "),
        ),
        ("Maximum sessions", profile.max_sessions.to_string()),
        ("Workspace roots", profile.workspace_roots.join("\n")),
        (
            "Approval policies",
            profile
                .approval_policies
                .iter()
                .map(mochiba_webui_settings_core::record_page::label)
                .collect::<Vec<_>>()
                .join(", "),
        ),
        (
            "Session permissions",
            profile
                .allowed_actions
                .iter()
                .map(mochiba_webui_settings_core::record_page::label)
                .collect::<Vec<_>>()
                .join(", "),
        ),
        ("Execution target", execution),
        ("Network access", network),
        (
            "Service tunnels",
            profile
                .tunnel_ids
                .iter()
                .map(|id| {
                    network_names
                        .as_ref()
                        .and_then(|v| v.as_ref().ok())
                        .and_then(|(_, tunnels)| tunnels.iter().find(|row| row.value.id == *id))
                        .map_or_else(
                            || "Unavailable tunnel".to_owned(),
                            |row| {
                                format!(
                                    "{} · {}:{}",
                                    row.value.label, row.value.host, row.value.port
                                )
                            },
                        )
                })
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        (
            "Runtime requirements",
            profile
                .runtime
                .required
                .iter()
                .map(mochiba_webui_settings_core::record_page::label)
                .collect::<Vec<_>>()
                .join(", "),
        ),
        (
            "Enabled skills",
            profile
                .skill_ids
                .iter()
                .map(|id| {
                    names
                        .as_ref()
                        .and_then(|v| v.as_ref().ok())
                        .and_then(|(skills, _, _)| skills.iter().find(|s| s.id == *id))
                        .map_or_else(
                            || "Unavailable skill".to_owned(),
                            |s| s.value.definition.name.clone(),
                        )
                })
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        (
            "Secret bindings",
            profile
                .secret_bindings
                .iter()
                .map(|binding| {
                    let label = names
                        .as_ref()
                        .and_then(|v| v.as_ref().ok())
                        .and_then(|(_, secrets, _)| {
                            secrets
                                .iter()
                                .find(|s| s.metadata.id == binding.credential_id)
                        })
                        .map_or("Unavailable secret", |s| s.metadata.label.as_str());
                    format_secret_binding_summary(label, binding)
                })
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        (
            "Allowed ACP agents",
            profile
                .acp_agent_ids
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", "),
        ),
        (
            "External MCP servers",
            if profile.allowed_mcp_server_ids.is_empty() {
                "Strict lockdown (none)".to_owned()
            } else {
                profile
                    .allowed_mcp_server_ids
                    .iter()
                    .map(|id| {
                        names
                            .as_ref()
                            .and_then(|v| v.as_ref().ok())
                            .and_then(|(_, _, servers)| {
                                servers.iter().find(|row| row.value.id == *id)
                            })
                            .map_or_else(
                                || id.clone(),
                                |row| format!("{} ({})", row.value.name, row.value.id),
                            )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            },
        ),
        (
            "Assets",
            profile
                .assets
                .iter()
                .map(|v| v.target.clone())
                .collect::<Vec<_>>()
                .join("\n"),
        ),
    ];
    let mut fields = fields;
    fields.extend(crate::agent_tools::profile_summary_rows(
        &profile.agent_tools,
    ));
    rsx! {if matches!(&*network_names,Some(Err(_))){p{role:"alert","Network names could not be loaded."}button{onclick:move |_|network_catalog.restart(),"Retry networking"}}div{class:"record-page",div{class:"record-heading",button{onclick:move |_|onnavigate.call(Route::Page("profiles".to_owned())),"← Back to profiles"}if is_admin{div{class:"settings-actions",crate::profile_duplicate::DuplicateProfile{client:client.clone(),profile:profile.clone(),revision,oncreated:move |id|onnavigate.call(Route::ViewProfile(id))}button{class:"primary",onclick:move |_|onnavigate.call(Route::EditProfile(id)),"Edit profile"}}}}h2{"{profile.name}"}if matches!(profile.runtime.network,NetworkAccess::Policy{..})||!profile.tunnel_ids.is_empty(){mochiba_webui_settings_core::shared::SetupLink{page:"networking",label:"View network policies and tunnels"}}dl{class:"record-details",for (label,value) in fields{dt{"{label}"}dd{if value.is_empty(){"None"}else{"{value}"}}}}}}
}

fn format_secret_binding_summary(
    label: &str,
    binding: &gatehouse_wire::ProfileSecretBinding,
) -> String {
    match binding.delivery {
        CredentialDeliveryMode::EgressInjected { .. } => {
            let slot = binding.credential_slot.as_deref().unwrap_or("unassigned");
            if binding.environment_name.is_empty() {
                format!("{label} · Egress Injected · slot:{slot}")
            } else {
                format!(
                    "{label} · Egress Injected · slot:{slot} (placeholder {})",
                    binding.environment_name
                )
            }
        }
        CredentialDeliveryMode::SshProxy => {
            let slot = binding.credential_slot.as_deref().unwrap_or("unassigned");
            format!("{label} · Git SSH Proxy · slot:{slot}")
        }
        CredentialDeliveryMode::DirectEnv | CredentialDeliveryMode::DirectAuthFile => {
            format!(
                "{label} · Direct Env (Legacy) -> {}",
                binding.environment_name
            )
        }
    }
}
