use std::io::Write;
use std::path::Path;
use std::time::Duration;

use orch_runtime::SecretString;

use crate::CoreError;

const DIRECT_LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

/// Resolve up to 4 unicast TCP endpoints for a configured direct MCP HTTPS URL.
pub(crate) async fn resolve_direct_endpoint_addrs(url: &url::Url) -> Vec<std::net::SocketAddr> {
    let Some(host) = url.host_str() else {
        return Vec::new();
    };
    let Some(port) = url.port_or_known_default() else {
        return Vec::new();
    };
    let trimmed = host.trim_matches(['[', ']']);
    if let Ok(ip) = trimmed.parse::<std::net::IpAddr>() {
        if !ip.is_unspecified() && !ip.is_multicast() && port != 0 {
            return vec![std::net::SocketAddr::new(ip, port)];
        }
        return Vec::new();
    }
    let Ok(Ok(addrs)) = tokio::time::timeout(
        DIRECT_LOOKUP_TIMEOUT,
        tokio::net::lookup_host((trimmed, port)),
    )
    .await
    else {
        return Vec::new();
    };
    let mut resolved = Vec::new();
    for addr in addrs {
        let ip = addr.ip();
        if !ip.is_unspecified()
            && !ip.is_multicast()
            && addr.port() != 0
            && !resolved.contains(&addr)
        {
            resolved.push(addr);
            if resolved.len() == 4 {
                break;
            }
        }
    }
    resolved
}

pub(super) fn mint_bridge_token() -> Result<SecretString, CoreError> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|_| CoreError::Conflict("could not generate MCP token"))?;
    Ok(SecretString::new(hex::encode(raw)))
}

pub(super) fn stage_vm_ca_bundle(home: &Path, pem: &str) -> Result<(), CoreError> {
    let dir = home.join(".mochiba");
    std::fs::create_dir_all(&dir).map_err(|e| CoreError::io("create VM CA dir", e))?;
    set_mode(&dir, 0o755)?;
    let ca_path = dir.join("mcp-ca.pem");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&ca_path)
        .map_err(|e| CoreError::io("create VM MCP CA file", e))?;
    file.write_all(pem.as_bytes())
        .map_err(|e| CoreError::io("write VM MCP CA file", e))?;
    file.sync_all()
        .map_err(|e| CoreError::io("sync VM MCP CA file", e))?;
    set_mode(&ca_path, 0o444)
}

pub(super) fn set_mode(path: &Path, mode: u32) -> Result<(), CoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
            .map_err(|e| CoreError::io("chmod MCP artifact", e))?;
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
    Ok(())
}

pub(super) fn chown_best_effort(path: &Path, uid: u32, gid: u32) {
    #[cfg(unix)]
    {
        let _ = nix::unistd::chown(
            path,
            Some(nix::unistd::Uid::from_raw(uid)),
            Some(nix::unistd::Gid::from_raw(gid)),
        );
    }
    #[cfg(not(unix))]
    let _ = (path, uid, gid);
}
