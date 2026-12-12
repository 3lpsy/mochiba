use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use gatehouse_wire::{DestinationPattern, EgressRule, SshKeyPurpose};

use crate::EgressError;

/// Generated sandbox SSH client config and ergonomic Git env vars (not a security boundary).
/// Repo, operation, and refspec permissions remain enforced by the remote Git server key scope.
#[derive(Debug, Clone)]
pub struct GeneratedGitSshFiles {
    pub config_path: PathBuf,
    pub known_hosts_path: PathBuf,
    pub env_vars: BTreeMap<String, String>,
}

/// Target mapping for one Git SSH egress rule bound to a local TCP tunnel endpoint.
#[derive(Debug, Clone)]
pub struct GitSshTunnelBinding {
    pub host: String,
    pub remote_port: u16,
    pub local_tunnel_addr: SocketAddr,
    pub allowed_users: Vec<String>,
    pub known_hosts: String,
    pub allow_unbound_host_key: bool,
    pub url_aliases: Vec<String>,
}

/// Extracts `GitSshTunnelBinding` entries for `SshAuth` rules across all configured ports.
pub fn collect_git_ssh_targets(rules: &[&EgressRule]) -> Vec<(String, u16, GitSshTunnelBinding)> {
    let mut out = Vec::new();
    for rule in rules {
        let Some(git_ssh) = &rule.matcher.git_ssh else {
            continue;
        };
        if git_ssh.key_purpose != SshKeyPurpose::SshAuth {
            continue;
        }
        let DestinationPattern::Host { name } = &rule.matcher.destination else {
            continue;
        };
        let ports: &[u16] = if rule.matcher.ports.is_empty() {
            &[22]
        } else {
            &rule.matcher.ports
        };
        for &remote_port in ports {
            let binding = GitSshTunnelBinding {
                host: name.clone(),
                remote_port,
                local_tunnel_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
                allowed_users: git_ssh.allowed_users.clone(),
                known_hosts: git_ssh.known_hosts.clone(),
                allow_unbound_host_key: git_ssh.allow_unbound_host_key,
                url_aliases: git_ssh.url_aliases.clone(),
            };
            out.push((name.clone(), remote_port, binding));
        }
    }
    out
}

/// Writes hardened `<session_home>/ssh/{config,known_hosts}` (0600) and computes sandbox env vars.
pub fn write_git_ssh_files(
    host_ssh_dir: &Path,
    runtime_ssh_dir: &Path,
    runtime_agent_sock: &Path,
    bindings: &[GitSshTunnelBinding],
) -> Result<GeneratedGitSshFiles, EgressError> {
    std::fs::create_dir_all(host_ssh_dir)?;
    let _ = std::fs::set_permissions(host_ssh_dir, std::fs::Permissions::from_mode(0o700));
    let config_host = host_ssh_dir.join("config");
    let known_hosts_host = host_ssh_dir.join("known_hosts");
    let config_runtime = runtime_ssh_dir.join("config");
    let known_hosts_runtime = runtime_ssh_dir.join("known_hosts");

    let mut known_hosts_buf = String::new();
    let mut config_buf = String::new();
    let mut rewrites: Vec<(String, String)> = Vec::new();

    for (idx, b) in bindings.iter().enumerate() {
        if !b.known_hosts.trim().is_empty() {
            known_hosts_buf.push_str(b.known_hosts.trim());
            known_hosts_buf.push('\n');
        }
        let user = b.allowed_users.first().map_or("git", String::as_str);
        let alias = format!("mochiba-git-{idx}");
        let host_key_alias = if b.remote_port == 22 {
            b.host.clone()
        } else {
            format!("[{}]:{}", b.host, b.remote_port)
        };
        let pubkey_mode = if b.allow_unbound_host_key {
            "yes"
        } else {
            "host-bound"
        };
        let _ = write!(
            config_buf,
            "Host {} {alias}\n\
             \x20\x20HostName {}\n\
             \x20\x20Port {}\n\
             \x20\x20HostKeyAlias {host_key_alias}\n\
             \x20\x20User {user}\n\
             \x20\x20IdentityAgent {}\n\
             \x20\x20UserKnownHostsFile {}\n\
             \x20\x20GlobalKnownHostsFile /dev/null\n\
             \x20\x20StrictHostKeyChecking yes\n\
             \x20\x20IdentitiesOnly yes\n\
             \x20\x20ForwardAgent no\n\
             \x20\x20PubkeyAuthentication {pubkey_mode}\n\n",
            b.host,
            b.local_tunnel_addr.ip(),
            b.local_tunnel_addr.port(),
            runtime_agent_sock.display(),
            known_hosts_runtime.display(),
        );

        for url_alias in &b.url_aliases {
            rewrites.push((
                format!("url.ssh://{user}@{alias}/.insteadOf"),
                url_alias.clone(),
            ));
        }
    }

    write_file_0600(&known_hosts_host, known_hosts_buf.as_bytes())?;
    write_file_0600(&config_host, config_buf.as_bytes())?;

    let mut env_vars = BTreeMap::new();
    env_vars.insert(
        "SSH_AUTH_SOCK".into(),
        runtime_agent_sock.display().to_string(),
    );
    env_vars.insert(
        "GIT_SSH_COMMAND".into(),
        format!(
            "ssh -F {}",
            shell_single_quote(&config_runtime.display().to_string())
        ),
    );
    env_vars.insert("GIT_SSH_VARIANT".into(), "ssh".into());
    if !rewrites.is_empty() {
        env_vars.insert("GIT_CONFIG_COUNT".into(), rewrites.len().to_string());
        for (i, (k, v)) in rewrites.into_iter().enumerate() {
            env_vars.insert(format!("GIT_CONFIG_KEY_{i}"), k);
            env_vars.insert(format!("GIT_CONFIG_VALUE_{i}"), v);
        }
    }

    Ok(GeneratedGitSshFiles {
        config_path: config_host,
        known_hosts_path: known_hosts_host,
        env_vars,
    })
}

fn write_file_0600(path: &Path, data: &[u8]) -> Result<(), EgressError> {
    std::fs::write(path, data)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
