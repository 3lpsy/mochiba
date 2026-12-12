use crate::{BoatDeployConfig, config::is_valid_gatehouse_bin};
use base64::{Engine, engine::general_purpose::STANDARD};
use deployer::{Bootstrap, DeployError};
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

const MAX_ENDPOINT_BYTES: usize = 2_048;

/// Builds a POSIX `/bin/sh` enrollment script that stages bootstrap files via heredocs and unlinks the token.
pub(crate) fn enroll_command(
    cfg: &BoatDeployConfig,
    id: Uuid,
    bootstrap: &Bootstrap,
) -> Result<Zeroizing<String>, DeployError> {
    bootstrap.ensure_zero_secret()?;
    ensure_valid_endpoint(&bootstrap.endpoint)?;
    let gatehouse_bin = ensure_valid_gatehouse_bin(cfg)?;

    let ca_b64 = STANDARD.encode(bootstrap.server_ca.as_bytes());
    let config_b64 = STANDARD.encode(bootstrap.orchestrator_config.as_bytes());
    let token_b64 = Zeroizing::new(STANDARD.encode(bootstrap.token.as_bytes()));

    let quoted_bin = shell_single_quote(gatehouse_bin);
    let quoted_endpoint = shell_single_quote(&bootstrap.endpoint);
    let quoted_machine_name = shell_single_quote(&Bootstrap::machine_name(id));

    let script = format!(
        "set -eu\n\
         umask 077\n\
         [ -x {quoted_bin} ]\n\
         mkdir -p /var/lib/mochiba /var/lib/mochiba/bootstrap /var/lib/mochiba-worker /var/lib/mochiba-worker/workspaces /var/lib/mochiba-worker/identity /var/lib/mochiba-worker/sessions\n\
         chmod 0700 /var/lib/mochiba /var/lib/mochiba/bootstrap /var/lib/mochiba-worker /var/lib/mochiba-worker/workspaces /var/lib/mochiba-worker/identity /var/lib/mochiba-worker/sessions\n\
         trap 'rm -f /var/lib/mochiba/bootstrap/token' EXIT HUP INT TERM\n\
         rm -f /var/lib/mochiba/bootstrap/ca.pem && base64 -d <<'MOCHIBA_CA_EOF' > /var/lib/mochiba/bootstrap/ca.pem\n\
         {ca_b64}\n\
         MOCHIBA_CA_EOF\n\
         chmod 0600 /var/lib/mochiba/bootstrap/ca.pem\n\
         rm -f /var/lib/mochiba/bootstrap/worker.toml && base64 -d <<'MOCHIBA_CONFIG_EOF' > /var/lib/mochiba/bootstrap/worker.toml\n\
         {config_b64}\n\
         MOCHIBA_CONFIG_EOF\n\
         chmod 0600 /var/lib/mochiba/bootstrap/worker.toml\n\
         rm -f /var/lib/mochiba/bootstrap/token && base64 -d <<'MOCHIBA_TOKEN_EOF' > /var/lib/mochiba/bootstrap/token\n\
         {token_b64}\n\
         MOCHIBA_TOKEN_EOF\n\
         chmod 0600 /var/lib/mochiba/bootstrap/token\n\
         HOME=/var/lib/mochiba-worker GATEHOUSE_ORCH_CONFIG=/var/lib/mochiba/bootstrap/worker.toml {quoted_bin} orchestrator enroll --endpoint {quoted_endpoint} --server-ca /var/lib/mochiba/bootstrap/ca.pem --bootstrap-token-file /var/lib/mochiba/bootstrap/token --machine-name {quoted_machine_name} --identity-dir /var/lib/mochiba-worker/identity\n\
         rm -f /var/lib/mochiba/bootstrap/token\n",
        token_b64 = token_b64.as_str(),
    );
    Ok(Zeroizing::new(script))
}

/// Builds a token-free POSIX `/bin/sh` command to launch the enrolled orchestrator daemon detached.
pub(crate) fn daemon_command(cfg: &BoatDeployConfig) -> Result<Zeroizing<String>, DeployError> {
    let gatehouse_bin = ensure_valid_gatehouse_bin(cfg)?;
    let quoted_bin = shell_single_quote(gatehouse_bin);
    Ok(Zeroizing::new(format!(
        "set -eu; umask 077; [ -x {quoted_bin} ]; export HOME=/var/lib/mochiba-worker; export GATEHOUSE_ORCH_CONFIG=/var/lib/mochiba/bootstrap/worker.toml; exec {quoted_bin} orchestrator daemon --identity-dir /var/lib/mochiba-worker/identity"
    )))
}

fn ensure_valid_gatehouse_bin(cfg: &BoatDeployConfig) -> Result<&str, DeployError> {
    if !is_valid_gatehouse_bin(&cfg.gatehouse_bin) {
        return Err(DeployError::Invalid);
    }
    cfg.gatehouse_bin.to_str().ok_or(DeployError::Invalid)
}

fn ensure_valid_endpoint(endpoint: &str) -> Result<(), DeployError> {
    if endpoint.is_empty()
        || endpoint.len() > MAX_ENDPOINT_BYTES
        || endpoint.bytes().any(|b| {
            b < 0x20 || b == 0x7f || b.is_ascii_whitespace() || matches!(b, b'\'' | b'"' | b'\\')
        })
    {
        return Err(DeployError::Invalid);
    }
    let parsed = Url::parse(endpoint).map_err(|_| DeployError::Invalid)?;
    if parsed.scheme() != "https"
        || parsed.host_str().is_none_or(str::is_empty)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(DeployError::Invalid);
    }
    Ok(())
}

fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
