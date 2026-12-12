use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use orch_runtime::{NetworkIsolationSpec, RuntimeError};
use sha2::{Digest, Sha256};

use super::model::{AppliedRuleHandle, EnforcementTarget, EnforcerStatus, FirewallEngine};
use super::runner::{FirewallCommandRunner, SystemFirewallCommandRunner};
use super::trait_def::NetworkEnforcer;
use super::{iptables, nftables};

/// Host-side packet firewall enforcer for container bridges and Firecracker TAP interfaces.
pub struct HostPacketEnforcer {
    engine: FirewallEngine,
    binary: PathBuf,
    runner: Arc<dyn FirewallCommandRunner>,
    verified: AtomicBool,
}

impl HostPacketEnforcer {
    pub fn new(engine: FirewallEngine, binary: Option<PathBuf>) -> Self {
        Self::with_runner(engine, binary, Arc::new(SystemFirewallCommandRunner))
    }

    pub fn with_runner(
        engine: FirewallEngine,
        binary: Option<PathBuf>,
        runner: Arc<dyn FirewallCommandRunner>,
    ) -> Self {
        let binary = binary.unwrap_or_else(|| match engine {
            FirewallEngine::Nftables => PathBuf::from("nft"),
            FirewallEngine::Iptables => PathBuf::from("iptables"),
        });
        Self {
            engine,
            binary,
            runner,
            verified: AtomicBool::new(false),
        }
    }

    pub fn engine(&self) -> FirewallEngine {
        self.engine
    }
}

#[async_trait]
impl NetworkEnforcer for HostPacketEnforcer {
    async fn verify(&self) -> Result<EnforcerStatus, RuntimeError> {
        let result = match self.engine {
            FirewallEngine::Nftables => nftables::verify(self.runner.as_ref(), &self.binary).await,
            FirewallEngine::Iptables => iptables::verify(self.runner.as_ref(), &self.binary).await,
        };
        let (is_verified, detail) = match result {
            Ok(pair) => pair,
            Err(error) => (false, error.to_string()),
        };
        self.verified.store(is_verified, Ordering::SeqCst);
        Ok(EnforcerStatus {
            is_verified,
            backend: match self.engine {
                FirewallEngine::Nftables => "nftables".to_owned(),
                FirewallEngine::Iptables => "iptables".to_owned(),
            },
            detail,
        })
    }

    fn is_verified(&self) -> bool {
        self.verified.load(Ordering::SeqCst)
    }

    async fn apply(
        &self,
        target: &EnforcementTarget,
        isolation: &NetworkIsolationSpec,
    ) -> Result<AppliedRuleHandle, RuntimeError> {
        isolation.ensure_valid()?;
        if !self.is_verified() {
            return Err(RuntimeError::Unsupported(
                "host packet firewall enforcer is not verified",
            ));
        }
        let iface = match target {
            EnforcementTarget::ContainerBridge { bridge_name } => bridge_name.as_str(),
            EnforcementTarget::TapInterface { tap_name } => tap_name.as_str(),
            _ => {
                return Err(RuntimeError::Unsupported(
                    "host packet enforcer only targets container bridges and TAP interfaces",
                ));
            }
        };
        ensure_interface_name(iface)?;
        let chain = derive_chain_name(self.engine, &isolation.session_key);
        let handle_id = match self.engine {
            FirewallEngine::Nftables => {
                nftables::apply(self.runner.as_ref(), &self.binary, iface, &chain, isolation)
                    .await?;
                format!("nft:{chain}:{iface}")
            }
            FirewallEngine::Iptables => {
                iptables::apply(self.runner.as_ref(), &self.binary, iface, &chain, isolation)
                    .await?;
                format!("ipt:{chain}:{iface}")
            }
        };
        Ok(AppliedRuleHandle { handle_id })
    }

    async fn remove(&self, handle_id: &str) -> Result<(), RuntimeError> {
        let (prefix, chain, iface) = parse_handle(handle_id)?;
        match prefix {
            "nft" => nftables::remove(self.runner.as_ref(), &self.binary, chain).await,
            "ipt" => iptables::remove(self.runner.as_ref(), &self.binary, iface, chain).await,
            _ => Err(RuntimeError::invalid(
                "firewall_handle",
                "unknown firewall handle engine prefix",
            )),
        }
    }
}

fn ensure_interface_name(iface: &str) -> Result<(), RuntimeError> {
    let is_valid = !iface.is_empty()
        && iface.len() <= 15
        && iface
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte));
    if !is_valid {
        return Err(RuntimeError::invalid(
            "interface",
            "must be a valid 1-15 character Linux interface name",
        ));
    }
    Ok(())
}

/// Derive a collision-resistant chain name from `SHA-256(session_key)` so `UUIDv7` timestamps never collide.
pub(super) fn derive_chain_name(engine: FirewallEngine, session_key: &str) -> String {
    let digest = Sha256::digest(session_key.as_bytes());
    let suffix = hex::encode(&digest[..9]);
    match engine {
        FirewallEngine::Nftables => format!("gh_{suffix}"),
        FirewallEngine::Iptables => format!("GH_{}", suffix.to_ascii_uppercase()),
    }
}

fn parse_handle(handle_id: &str) -> Result<(&str, &str, &str), RuntimeError> {
    let mut parts = handle_id.split(':');
    let Some(prefix) = parts.next() else {
        return Err(RuntimeError::invalid(
            "firewall_handle",
            "missing engine prefix",
        ));
    };
    let Some(chain) = parts.next() else {
        return Err(RuntimeError::invalid(
            "firewall_handle",
            "missing chain identifier",
        ));
    };
    let Some(iface) = parts.next() else {
        return Err(RuntimeError::invalid(
            "firewall_handle",
            "missing interface identifier",
        ));
    };
    if parts.next().is_some() {
        return Err(RuntimeError::invalid(
            "firewall_handle",
            "unexpected trailing handle segments",
        ));
    }
    let valid_chain = (chain.starts_with("gh_") || chain.starts_with("GH_"))
        && chain.len() <= 24
        && chain
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
    if !valid_chain {
        return Err(RuntimeError::invalid(
            "firewall_handle",
            "invalid managed chain identifier",
        ));
    }
    ensure_interface_name(iface)?;
    Ok((prefix, chain, iface))
}
