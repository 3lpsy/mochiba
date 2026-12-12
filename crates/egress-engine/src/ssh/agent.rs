use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gatehouse_wire::{EgressTrafficDecision, ServiceProtocol, SshKeyPurpose};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncRead, AsyncWrite};

use super::agent_keys::{
    BoundKeyMeta, CachedPublicKey, load_session_ssh_metadata, load_signing_key_for_slot,
};
use super::agent_proto::{
    SessionBindState, parse_session_bind, record_ssh_event, validate_sshsig_git,
    validate_userauth_request,
};
use super::key::verify_ssh_signature;
use super::wire::{SshReader, SshWriter, read_agent_packet, write_agent_packet};
use crate::policy::{EgressEvalInput, EgressEvalOutcome, EvalMethod};
use crate::{EgressEngine, EgressError, EgressSessionContext};

const SSH_AGENT_FAILURE: u8 = 5;
const SSH_AGENT_SUCCESS: u8 = 6;
const SSH_AGENTC_REQUEST_IDENTITIES: u8 = 11;
const SSH_AGENT_IDENTITIES_ANSWER: u8 = 12;
const SSH_AGENTC_SIGN_REQUEST: u8 = 13;
const SSH_AGENT_SIGN_RESPONSE: u8 = 14;
const SSH_AGENTC_EXTENSION: u8 = 27;
const MAX_PACKETS_PER_WINDOW: u32 = 64;
const RATE_WINDOW: Duration = Duration::from_secs(1);

/// Serves one filtered SSH agent stream with a strict 3-opcode allowlist (`11`, `27`, `13`).
pub async fn serve_ssh_agent_connection<S>(
    mut stream: S,
    engine: Arc<EgressEngine>,
    ctx: Arc<EgressSessionContext>,
) -> Result<(), EgressError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut session_bind: Option<SessionBindState> = None;
    let mut pub_cache: BTreeMap<String, CachedPublicKey> = BTreeMap::new();
    let mut window_start = Instant::now();
    let mut window_count = 0_u32;

    while let Some(packet) = read_agent_packet(&mut stream).await? {
        if window_start.elapsed() >= RATE_WINDOW {
            window_start = Instant::now();
            window_count = 0;
        }
        window_count += 1;
        if window_count > MAX_PACKETS_PER_WINDOW {
            write_agent_packet(&mut stream, &[SSH_AGENT_FAILURE]).await?;
            continue;
        }
        let Some(&opcode) = packet.first() else {
            write_agent_packet(&mut stream, &[SSH_AGENT_FAILURE]).await?;
            continue;
        };
        if !matches!(
            opcode,
            SSH_AGENTC_REQUEST_IDENTITIES | SSH_AGENTC_EXTENSION | SSH_AGENTC_SIGN_REQUEST
        ) {
            write_agent_packet(&mut stream, &[SSH_AGENT_FAILURE]).await?;
            continue;
        }
        let body = &packet[1..];
        let entries = load_session_ssh_metadata(&engine, &ctx, &mut pub_cache).await;

        let reply = match opcode {
            SSH_AGENTC_REQUEST_IDENTITIES => handle_request_identities(&entries),
            SSH_AGENTC_EXTENSION => {
                handle_extension(body, &entries, &mut session_bind, &engine, &ctx).await
            }
            SSH_AGENTC_SIGN_REQUEST => {
                handle_sign_request(body, &entries, session_bind.as_ref(), &engine, &ctx).await
            }
            _ => unreachable!(),
        };
        write_agent_packet(&mut stream, &reply).await?;
    }
    Ok(())
}

fn handle_request_identities(entries: &[BoundKeyMeta]) -> Vec<u8> {
    // Deduplicate advertised public keys when multiple rules/ports share one slot.
    let mut seen: Vec<&[u8]> = Vec::new();
    let mut unique: Vec<&BoundKeyMeta> = Vec::new();
    for entry in entries {
        let blob = entry.pubkey.public_blob.as_slice();
        if !seen.iter().any(|b| bool::from(b.ct_eq(blob))) {
            seen.push(blob);
            unique.push(entry);
        }
    }
    let mut w = SshWriter::new();
    w.write_u8(SSH_AGENT_IDENTITIES_ANSWER);
    w.write_u32(u32::try_from(unique.len()).unwrap_or(u32::MAX));
    for entry in unique {
        w.write_bytes(&entry.pubkey.public_blob);
        w.write_str(&format!("mochiba:{}:{}", entry.host, entry.credential_slot));
    }
    w.into_bytes()
}

async fn handle_extension(
    body: &[u8],
    entries: &[BoundKeyMeta],
    session_bind: &mut Option<SessionBindState>,
    engine: &EgressEngine,
    ctx: &EgressSessionContext,
) -> Vec<u8> {
    let started = Instant::now();
    if session_bind.is_some() {
        return vec![SSH_AGENT_FAILURE];
    }
    let Ok(parsed) = parse_session_bind(body) else {
        return vec![SSH_AGENT_FAILURE];
    };
    if parsed.is_forwarding {
        record_ssh_event(
            engine,
            ctx,
            "unknown.local",
            22,
            EgressTrafficDecision::GitSshDenied,
            None,
            None,
            None,
            None,
            None,
            started,
            "agent forwarding rejected on session-bind@openssh.com",
        )
        .await;
        return vec![SSH_AGENT_FAILURE];
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());

    // Record only the exact rule IDs whose own known_hosts verified this host key + signature.
    let mut verified_rule_ids = BTreeSet::new();
    for entry in entries {
        if entry.git_ssh.key_purpose != SshKeyPurpose::SshAuth || entry.known_hosts.is_empty() {
            continue;
        }
        let Ok(raw_host_key) =
            entry
                .known_hosts
                .verify_host_key(&entry.host, entry.port, &parsed.host_key_blob, now)
        else {
            continue;
        };
        if verify_ssh_signature(&raw_host_key, &parsed.session_id, &parsed.signature_blob).is_ok() {
            verified_rule_ids.insert(entry.rule_id.clone());
        }
    }
    if !verified_rule_ids.is_empty() {
        *session_bind = Some(SessionBindState {
            session_id: parsed.session_id,
            host_key_blob: parsed.host_key_blob,
            verified_rule_ids,
        });
        return vec![SSH_AGENT_SUCCESS];
    }
    record_ssh_event(
        engine,
        ctx,
        "unknown.local",
        22,
        EgressTrafficDecision::GitSshDenied,
        None,
        None,
        None,
        None,
        None,
        started,
        "session-bind@openssh.com failed pinned known_hosts verification",
    )
    .await;
    vec![SSH_AGENT_FAILURE]
}

#[allow(clippy::too_many_lines)]
async fn handle_sign_request(
    body: &[u8],
    entries: &[BoundKeyMeta],
    session_bind: Option<&SessionBindState>,
    engine: &EgressEngine,
    ctx: &EgressSessionContext,
) -> Vec<u8> {
    let started = Instant::now();
    let mut r = SshReader::new(body);
    let (Ok(key_blob), Ok(data), Ok(flags)) = (r.read_bytes(), r.read_bytes(), r.read_u32()) else {
        return vec![SSH_AGENT_FAILURE];
    };
    if !r.is_empty() || (flags != 0 && flags != 2 && flags != 4) {
        return vec![SSH_AGENT_FAILURE];
    }

    let matching: Vec<&BoundKeyMeta> = entries
        .iter()
        .filter(|e| bool::from(e.pubkey.public_blob.as_slice().ct_eq(key_blob)))
        .collect();
    if matching.is_empty() {
        return vec![SSH_AGENT_FAILURE];
    }

    // Evaluate all candidate entries sharing this key_blob instead of stopping at the first.
    let mut last_err: Option<(&BoundKeyMeta, String)> = None;
    let mut chosen: Option<(&BoundKeyMeta, Option<String>)> = None;
    for entry in &matching {
        let check = match entry.git_ssh.key_purpose {
            SshKeyPurpose::GitSigning => validate_sshsig_git(data).map(|()| None),
            SshKeyPurpose::SshAuth => {
                validate_userauth_request(data, entry, session_bind).map(Some)
            }
        };
        match check {
            Ok(user) => {
                // Verify live policy still allows this (host, port, user, purpose).
                let denied = {
                    let pol = ctx.policy.read().await;
                    matches!(
                        pol.evaluate(&EgressEvalInput {
                            host: &entry.host,
                            port: entry.port,
                            protocol: ServiceProtocol::GitSsh,
                            method: EvalMethod::NotApplicable,
                            raw_path: None,
                            resolved_ips: &[],
                            ssh_user: user.as_deref(),
                            ssh_key_purpose: Some(entry.git_ssh.key_purpose),
                        }),
                        EgressEvalOutcome::Deny { .. }
                    )
                };
                if denied {
                    last_err = Some((entry, "denied by live egress policy".into()));
                } else {
                    chosen = Some((entry, user));
                    break;
                }
            }
            Err(reason) => last_err = Some((entry, reason)),
        }
    }

    let Some((entry, ssh_user)) = chosen else {
        if let Some((entry, reason)) = last_err {
            record_ssh_event(
                engine,
                ctx,
                &entry.host,
                entry.port,
                EgressTrafficDecision::GitSshDenied,
                Some(entry.rule_id.clone()),
                (!entry.rule_label.is_empty()).then_some(entry.rule_label.clone()),
                Some(entry.credential_slot.clone()),
                None,
                Some(entry.pubkey.fingerprint.clone()),
                started,
                &reason,
            )
            .await;
        }
        return vec![SSH_AGENT_FAILURE];
    };

    let sign_res = load_signing_key_for_slot(engine, ctx, &entry.credential_slot)
        .await
        .and_then(|key| key.sign(data).map_err(|e| e.to_string()));
    match sign_res {
        Ok(sig_blob) => {
            record_ssh_event(
                engine,
                ctx,
                &entry.host,
                entry.port,
                EgressTrafficDecision::GitSshSigned,
                Some(entry.rule_id.clone()),
                (!entry.rule_label.is_empty()).then_some(entry.rule_label.clone()),
                Some(entry.credential_slot.clone()),
                ssh_user,
                Some(entry.pubkey.fingerprint.clone()),
                started,
                match entry.git_ssh.key_purpose {
                    SshKeyPurpose::SshAuth => "SSH userauth signed",
                    SshKeyPurpose::GitSigning => "Git SSHSIG commit/tag signed",
                },
            )
            .await;
            let mut w = SshWriter::new();
            w.write_u8(SSH_AGENT_SIGN_RESPONSE);
            w.write_bytes(&sig_blob);
            w.into_bytes()
        }
        Err(err) => {
            record_ssh_event(
                engine,
                ctx,
                &entry.host,
                entry.port,
                EgressTrafficDecision::GitSshDenied,
                Some(entry.rule_id.clone()),
                (!entry.rule_label.is_empty()).then_some(entry.rule_label.clone()),
                Some(entry.credential_slot.clone()),
                ssh_user,
                Some(entry.pubkey.fingerprint.clone()),
                started,
                &err,
            )
            .await;
            vec![SSH_AGENT_FAILURE]
        }
    }
}
