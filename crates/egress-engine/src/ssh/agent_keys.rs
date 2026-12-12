use std::collections::BTreeMap;

use gatehouse_wire::{
    DestinationPattern, EgressAction, GitSshMatch, InjectionPlacement, ServiceProtocol,
};

use super::key::{SshSigningKey, parse_openssh_public_key, ssh_fingerprint_sha256};
use super::known_hosts::KnownHosts;
use crate::policy::{EgressEvalInput, EgressEvalOutcome, EvalMethod};
use crate::{EgressEngine, EgressSessionContext};

/// Cached public metadata for an SSH slot so `REQUEST_IDENTITIES` never decrypts Vault keys.
#[derive(Clone)]
pub(super) struct CachedPublicKey {
    pub(super) key_type: String,
    pub(super) public_blob: Vec<u8>,
    pub(super) fingerprint: String,
}

/// Active policy entry binding a host/port rule to a cached SSH public key and `known_hosts`.
pub(super) struct BoundKeyMeta {
    pub(super) rule_id: String,
    pub(super) rule_label: String,
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) credential_slot: String,
    pub(super) git_ssh: GitSshMatch,
    pub(super) known_hosts: KnownHosts,
    pub(super) pubkey: CachedPublicKey,
}

/// Evaluates current policy (respecting Deny rules across all ports) and resolves public keys.
pub(super) async fn load_session_ssh_metadata(
    engine: &EgressEngine,
    ctx: &EgressSessionContext,
    pub_cache: &mut BTreeMap<String, CachedPublicKey>,
) -> Vec<BoundKeyMeta> {
    let rules = {
        let pol = ctx.policy.read().await;
        pol.git_ssh_rules()
            .into_iter()
            .filter(|rule| {
                let DestinationPattern::Host { name } = &rule.matcher.destination else {
                    return false;
                };
                let ports = if rule.matcher.ports.is_empty() {
                    &[22][..]
                } else {
                    &rule.matcher.ports
                };
                ports.iter().any(|&port| {
                    !matches!(
                        pol.evaluate(&EgressEvalInput {
                            host: name,
                            port,
                            protocol: ServiceProtocol::GitSsh,
                            method: EvalMethod::NotApplicable,
                            raw_path: None,
                            resolved_ips: &[],
                            ssh_user: None,
                            ssh_key_purpose: rule.matcher.git_ssh.as_ref().map(|g| g.key_purpose),
                        }),
                        EgressEvalOutcome::Deny { .. }
                    )
                })
            })
            .cloned()
            .collect::<Vec<_>>()
    };

    let mut out = Vec::new();
    for rule in rules {
        let Some(git_ssh) = rule.matcher.git_ssh.clone() else {
            continue;
        };
        let DestinationPattern::Host { name } = &rule.matcher.destination else {
            continue;
        };
        let EgressAction::InterceptAndInject { injections } = &rule.action else {
            continue;
        };
        let Ok(known_hosts) = KnownHosts::parse(&git_ssh.known_hosts) else {
            continue;
        };
        let ports: &[u16] = if rule.matcher.ports.is_empty() {
            &[22]
        } else {
            &rule.matcher.ports
        };
        for &port in ports {
            // Re-check explicit Deny per specific (host, port, purpose).
            let denied = {
                let pol = ctx.policy.read().await;
                matches!(
                    pol.evaluate(&EgressEvalInput {
                        host: name,
                        port,
                        protocol: ServiceProtocol::GitSsh,
                        method: EvalMethod::NotApplicable,
                        raw_path: None,
                        resolved_ips: &[],
                        ssh_user: None,
                        ssh_key_purpose: Some(git_ssh.key_purpose),
                    }),
                    EgressEvalOutcome::Deny { .. }
                )
            };
            if denied {
                continue;
            }
            for spec in injections {
                if !matches!(spec.placement, InjectionPlacement::GitSshAgent) {
                    continue;
                }
                let Some(pubkey) =
                    resolve_cached_public_key(engine, ctx, &spec.credential_slot, pub_cache).await
                else {
                    continue;
                };
                out.push(BoundKeyMeta {
                    rule_id: rule.id.clone(),
                    rule_label: rule.label.clone(),
                    host: name.clone(),
                    port,
                    credential_slot: spec.credential_slot.clone(),
                    git_ssh: git_ssh.clone(),
                    known_hosts: known_hosts.clone(),
                    pubkey,
                });
            }
        }
    }
    out
}

async fn resolve_cached_public_key(
    engine: &EgressEngine,
    ctx: &EgressSessionContext,
    slot: &str,
    cache: &mut BTreeMap<String, CachedPublicKey>,
) -> Option<CachedPublicKey> {
    if let Some(hit) = cache.get(slot) {
        return Some(hit.clone());
    }
    // Prefer pre-bound public key from SessionNetworkConfig so Vault stays untouched.
    if let Some(pub_line) = ctx
        .bindings
        .iter()
        .find(|b| b.credential_slot == slot)
        .and_then(|b| b.ssh_public_key.as_deref())
        && let Ok((key_type, public_blob)) = parse_openssh_public_key(pub_line)
    {
        let info = CachedPublicKey {
            key_type,
            fingerprint: ssh_fingerprint_sha256(&public_blob),
            public_blob,
        };
        cache.insert(slot.to_owned(), info.clone());
        return Some(info);
    }
    // Fallback for test/legacy callers without pre-bound public key: derive once and cache.
    let secret = engine.secrets().resolve(ctx.session_id, slot).await.ok()?;
    let pem = secret.as_str().ok()?;
    let key = SshSigningKey::from_pem(pem).ok()?;
    let info = CachedPublicKey {
        key_type: key.key_type().to_owned(),
        public_blob: key.public_blob().to_vec(),
        fingerprint: key.fingerprint().to_owned(),
    };
    cache.insert(slot.to_owned(), info.clone());
    Some(info)
}

/// Resolves ONLY the requested private signing key from Vault on `SIGN_REQUEST`.
pub(super) async fn load_signing_key_for_slot(
    engine: &EgressEngine,
    ctx: &EgressSessionContext,
    slot: &str,
) -> Result<SshSigningKey, String> {
    let secret = engine
        .secrets()
        .resolve(ctx.session_id, slot)
        .await
        .map_err(|e| e.to_string())?;
    let pem = secret.as_str().map_err(|e| e.to_string())?;
    SshSigningKey::from_pem(pem).map_err(|e| e.to_string())
}
