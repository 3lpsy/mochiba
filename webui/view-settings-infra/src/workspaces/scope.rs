use super::model::Options;
use dioxus::prelude::*;
use gatehouse_webui_api::Principal;
use gatehouse_wire::ExecutionTarget;
use gatehouse_workspace::{Workspace, WorkspaceSource};

/// Checks whether a workspace source can launch on the given profile execution target.
pub(crate) fn is_profile_target_supported(
    source: &WorkspaceSource,
    execution: &ExecutionTarget,
) -> bool {
    match source {
        WorkspaceSource::LocalDirectory { .. } => execution.is_worker_identity(),
        WorkspaceSource::Empty | WorkspaceSource::Git { .. } => {
            execution.is_staged_git_workspace_supported()
        }
    }
}

#[component]
pub(super) fn ScopeFields(
    mut value: Signal<Workspace>,
    options: Options,
    principal: Principal,
) -> Element {
    let current = value();
    let is_local_dir = matches!(current.source, WorkspaceSource::LocalDirectory { .. });
    rsx! {
        fieldset { class: "full workspace-profiles",
            legend { "Allowed profiles" }
            div { class: "choice-list",
                for profile in &options.profiles {
                    label { class: "check",
                        input { r#type: "checkbox", value: profile.value.id.to_string(), checked: current.allowed_profiles.contains(&profile.value.id),
                            onchange: { let id = profile.value.id; move |event: FormEvent| {
                                if event.checked() { value.write().allowed_profiles.insert(id); }
                                else { value.write().allowed_profiles.remove(&id); }
                            }}
                        }
                        span {"{profile.value.name}" if !is_profile_target_supported(&current.source, &profile.value.execution) {small{"Launch unavailable on this execution target"}}}

                    }
                }
            }
            if options.profiles.is_empty() { p { role: "status", "No profiles available. An administrator must grant profile access first." } }
            for id in current.allowed_profiles.iter().filter(|id| !options.profiles.iter().any(|p| p.value.id == **id)) {
                label { class: "check",
                    input { r#type: "checkbox", checked: true, onchange: { let id = *id; move |_| { value.write().allowed_profiles.remove(&id); } } }
                    "Unavailable profile · remove access"
                }
            }
            p { class: "field-help",
                if is_local_dir {
                    "Profiles control permissions and tools. Borrowed local directories require a local process or Firemage guest using the orchestrator identity."
                } else {
                    "Profiles control permissions and tools. Managed and Git workspaces support local, Firemage, Docker, Podman, Kubernetes, libvirt, Firecracker, and Bubblewrap targets when orchestrators advertise staged Git workspace support."
                }
            }
        }
        details { class: "full workspace-section",
            summary { "Sharing" }
            p { if current.access.users.is_empty() && current.access.teams.is_empty() { "Only the owner can use this workspace. Administrators can manage it." }
                else { "Selected users and team members may use the workspace. Editing remains with its owner and administrators." }
            }
            if principal.is_admin {
                fieldset { legend { "Users" }
                    div { class: "choice-list",
                        for user in options.users.iter().filter(|u| u.value.principal.actor_id != current.owner_id) {
                            label { class: "check",
                                input { r#type: "checkbox", checked: current.access.users.contains(&user.value.principal.actor_id),
                                    onchange: { let id = user.value.principal.actor_id; move |event: FormEvent| {
                                        if event.checked() { value.write().access.users.insert(id); }
                                        else { value.write().access.users.remove(&id); }
                                    }}
                                }
                                "{user.value.username}"
                                if !user.value.enabled { span { " · Disabled" } }
                            }
                        }
                    }
                }
            } else if !current.access.users.is_empty() {
                p { "Existing direct user grants are retained." }
                button { r#type: "button", onclick: move |_| value.write().access.users.clear(), "Remove all direct user grants" }
            } else { p { class: "field-help", "Share with a visible team below. Administrators can also grant access to individual users." } }
            fieldset { legend { "Teams" }
                div { class: "choice-list",
                    for team in &options.teams {
                        label { class: "check",
                            input { r#type: "checkbox", checked: current.access.teams.contains(&team.team.id), disabled: !team.team.is_active && !current.access.teams.contains(&team.team.id),
                                onchange: { let id = team.team.id.clone(); move |event: FormEvent| {
                                    if event.checked() { value.write().access.teams.insert(id.clone()); }
                                    else { value.write().access.teams.remove(&id); }
                                }}
                            }
                            "{team.team.name}"
                            if !team.team.is_active { span { " · Disabled" } }
                        }
                    }
                    for id in current.access.teams.iter().filter(|id| !options.teams.iter().any(|t| t.team.id == **id)) {
                        label { class: "check",
                            input { r#type: "checkbox", checked: true, onchange: { let id = id.clone(); move |_| { value.write().access.teams.remove(&id); } } }
                            "Unavailable team · remove access"
                        }
                    }
                }
                if options.teams.is_empty() { p { class: "field-help", "No teams available." } }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_profile_target_supported;
    use gatehouse_wire::{ExecutionTarget, SessionIdentity};
    use gatehouse_workspace::{AcquisitionRoute, WorkspaceSource};

    #[test]
    fn git_and_empty_allow_non_local_while_local_directory_requires_worker_identity() {
        let digest = format!("registry.example/agent@sha256:{}", "a".repeat(64));
        let non_local = [
            ExecutionTarget::Docker {
                image: digest.clone(),
                uid: 1000,
                gid: 1000,
            },
            ExecutionTarget::Podman {
                image: digest.clone(),
                uid: 1000,
                gid: 1000,
            },
            ExecutionTarget::Kubernetes {
                image: digest,
                uid: 10001,
                gid: 10001,
            },
            ExecutionTarget::Libvirt {
                image: None,
                uid: 1000,
                gid: 1000,
            },
            ExecutionTarget::Firecracker {
                image: None,
                uid: 1000,
                gid: 1000,
            },
            ExecutionTarget::Bwrap,
        ];
        let git = WorkspaceSource::Git {
            repository: "https://example.invalid/team/repo.git".into(),
            reference: "main".into(),
            credential_id: None,
            acquisition: AcquisitionRoute::Orchestrator,
            ssh_known_hosts: None,
            ca_pem: None,
        };
        let local_dir = WorkspaceSource::LocalDirectory {
            machine_id: "worker-1".into(),
            path: "/srv/workspaces/demo".into(),
        };
        for target in &non_local {
            assert!(is_profile_target_supported(&git, target));
            assert!(is_profile_target_supported(&WorkspaceSource::Empty, target));
            assert!(!is_profile_target_supported(&local_dir, target));
        }
        let daemon = ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        };
        assert!(is_profile_target_supported(&local_dir, &daemon));
        assert!(is_profile_target_supported(
            &local_dir,
            &ExecutionTarget::Firemage
        ));
    }
}
