//! SSH agent payload validators (`session-bind`, `userauth`, `SSHSIG`) and telemetry helper.

use std::collections::BTreeSet;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use gatehouse_wire::{EgressTrafficDecision, EgressTrafficEvent, ServiceProtocol};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use super::agent_keys::BoundKeyMeta;
use super::wire::SshReader;
use crate::http::{
    sanitize_telemetry_host, sanitize_telemetry_reason, sanitize_telemetry_ssh_user,
};
use crate::{EgressEngine, EgressError, EgressSessionContext};

const SSH_MSG_USERAUTH_REQUEST: u8 = 50;

pub(super) struct SessionBindState {
    pub session_id: Vec<u8>,
    pub host_key_blob: Vec<u8>,
    pub verified_rule_ids: BTreeSet<String>,
}

pub(super) struct ParsedSessionBind {
    pub host_key_blob: Vec<u8>,
    pub session_id: Vec<u8>,
    pub signature_blob: Vec<u8>,
    pub is_forwarding: bool,
}

pub(super) fn parse_session_bind(body: &[u8]) -> Result<ParsedSessionBind, EgressError> {
    let mut r = SshReader::new(body);
    if r.read_str()? != "session-bind@openssh.com" {
        return Err(EgressError::SshProtocol(
            "unsupported agent extension".into(),
        ));
    }
    let host_key_blob = r.read_bytes()?.to_vec();
    let session_id = r.read_bytes()?.to_vec();
    if session_id.is_empty() {
        return Err(EgressError::SshProtocol(
            "empty session_id in session-bind@openssh.com".into(),
        ));
    }
    let signature_blob = r.read_bytes()?.to_vec();
    let is_forwarding = r.read_bool()?;
    if !r.is_empty() {
        return Err(EgressError::SshProtocol(
            "trailing session-bind bytes".into(),
        ));
    }
    Ok(ParsedSessionBind {
        host_key_blob,
        session_id,
        signature_blob,
        is_forwarding,
    })
}

pub(super) fn validate_userauth_request(
    data: &[u8],
    entry: &BoundKeyMeta,
    session_bind: Option<&SessionBindState>,
) -> Result<String, String> {
    let mut r = SshReader::new(data);
    let session_id = r.read_bytes().map_err(|e| e.to_string())?;
    if r.read_u8().map_err(|e| e.to_string())? != SSH_MSG_USERAUTH_REQUEST {
        return Err("SIGN_REQUEST payload is not SSH_MSG_USERAUTH_REQUEST".into());
    }
    let user = r.read_str().map_err(|e| e.to_string())?;
    let service = r.read_str().map_err(|e| e.to_string())?;
    let method = r.read_str().map_err(|e| e.to_string())?;
    let has_sig = r.read_bool().map_err(|e| e.to_string())?;
    let key_alg = r.read_str().map_err(|e| e.to_string())?;
    let pub_blob = r.read_bytes().map_err(|e| e.to_string())?;

    if service != "ssh-connection" || !has_sig {
        return Err("invalid SSH userauth service or signature flag".into());
    }
    if key_alg != entry.pubkey.key_type
        || !bool::from(pub_blob.ct_eq(entry.pubkey.public_blob.as_slice()))
    {
        return Err("userauth key does not match bound identity".into());
    }
    if !entry.git_ssh.allowed_users.is_empty()
        && !entry.git_ssh.allowed_users.iter().any(|u| u == user)
    {
        return Err("SSH user is not in allowed_users".into());
    }

    match method {
        "publickey-hostbound-v00@openssh.com" => {
            let host_key_blob = r.read_bytes().map_err(|e| e.to_string())?;
            if !r.is_empty() {
                return Err("trailing bytes in hostbound userauth request".into());
            }
            let bind = session_bind
                .ok_or_else(|| "missing verified session-bind@openssh.com".to_owned())?;
            if !bind.verified_rule_ids.contains(&entry.rule_id)
                || !bool::from(bind.session_id.as_slice().ct_eq(session_id))
                || !bool::from(bind.host_key_blob.as_slice().ct_eq(host_key_blob))
            {
                return Err("hostbound userauth does not match verified session-bind".into());
            }
            Ok(user.to_owned())
        }
        "publickey" if entry.git_ssh.allow_unbound_host_key => {
            if !r.is_empty() {
                return Err("trailing bytes in unbound userauth request".into());
            }
            Ok(user.to_owned())
        }
        "publickey" => Err("host-bound SSH auth is required by policy".into()),
        _ => Err("unsupported SSH userauth method".into()),
    }
}

/// Validates OpenSSH `SSHSIG` payload strictly within the `"git"` namespace (`sha256`/`sha512`).
pub fn validate_sshsig_git(data: &[u8]) -> Result<(), String> {
    if !data.starts_with(b"SSHSIG") {
        return Err("GitSigning key refuses non-SSHSIG payload".into());
    }
    let mut r = SshReader::new(&data[6..]);
    let namespace = r.read_str().map_err(|e| e.to_string())?;
    let reserved = r.read_bytes().map_err(|e| e.to_string())?;
    let hash_alg = r.read_str().map_err(|e| e.to_string())?;
    let digest = r.read_bytes().map_err(|e| e.to_string())?;
    if !r.is_empty() {
        return Err("trailing bytes in SSHSIG payload".into());
    }
    if namespace != "git" || !reserved.is_empty() {
        return Err("SSHSIG must use namespace 'git' with empty reserved field".into());
    }
    match (hash_alg, digest.len()) {
        ("sha256", 32) | ("sha512", 64) => Ok(()),
        _ => Err("SSHSIG requires sha256 (32B) or sha512 (64B) digest".into()),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn record_ssh_event(
    engine: &EgressEngine,
    ctx: &EgressSessionContext,
    host: &str,
    port: u16,
    decision: EgressTrafficDecision,
    matched_rule_id: Option<String>,
    matched_rule_label: Option<String>,
    credential_slot: Option<String>,
    ssh_user: Option<String>,
    ssh_key_fingerprint: Option<String>,
    started: Instant,
    reason: &str,
) {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    engine
        .sink()
        .record(EgressTrafficEvent {
            event_id: Uuid::now_v7().to_string(),
            session_id: ctx.session_id,
            timestamp_unix_ms: ts.max(1),
            host: sanitize_telemetry_host(host),
            port: port.max(1),
            protocol: ServiceProtocol::GitSsh,
            method: None,
            path: None,
            decision,
            matched_rule_id,
            matched_rule_label,
            credential_slot,
            status_code: None,
            bytes_sent: 0,
            bytes_received: 0,
            latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            reason: sanitize_telemetry_reason(Some(reason.to_owned())),
            ssh_user: sanitize_telemetry_ssh_user(ssh_user.as_deref()),
            ssh_key_fingerprint,
            placement: ctx.placement,
        })
        .await;
}
