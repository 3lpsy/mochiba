use std::fmt::Write as _;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use orch_network::{AppliedRuleHandle, EnforcementTarget, EnforcerStatus, NetworkEnforcer};
use orch_runtime::{NetworkIsolationSpec, RuntimeError};

use crate::config::is_valid_identifier;
use crate::runner::{CommandRunner, virsh_args};

const NWFILTER_TIMEOUT: Duration = Duration::from_secs(10);

/// Managed per-session libvirt `nwfilter` enforcer backed by `virsh nwfilter-*`.
pub(crate) struct LibvirtNwFilterEnforcer {
    connection_uri: String,
    virsh_executable: String,
    state_directory: PathBuf,
    is_enabled: bool,
    runner: Arc<dyn CommandRunner>,
    verified: AtomicBool,
}

impl LibvirtNwFilterEnforcer {
    pub(crate) fn new(
        connection_uri: String,
        virsh_executable: String,
        state_directory: PathBuf,
        is_enabled: bool,
        runner: Arc<dyn CommandRunner>,
    ) -> Self {
        Self {
            connection_uri,
            virsh_executable,
            state_directory,
            is_enabled,
            runner,
            verified: AtomicBool::new(false),
        }
    }

    pub(crate) fn build_filter_xml(
        filter_name: &str,
        isolation: &NetworkIsolationSpec,
    ) -> Result<String, RuntimeError> {
        isolation.ensure_valid()?;
        if !filter_name.starts_with("gatehouse-nwf-") || !is_valid_identifier(filter_name) {
            return Err(RuntimeError::invalid(
                "nwfilter",
                "managed nwfilter name must start with gatehouse-nwf-",
            ));
        }
        let mut xml = String::with_capacity(1_024);
        let _ = writeln!(xml, "<filter name='{filter_name}' chain='root'>");
        // Permit ARP and DHCP required by libvirt bridge networking.
        xml.push_str(
            "  <rule action='accept' direction='inout' priority='100'><arp/></rule>\n\
             \x20 <rule action='accept' direction='out' priority='110'><udp dstportstart='67' dstportend='67'/></rule>\n\
             \x20 <rule action='accept' direction='in' priority='110'><udp srcportstart='67' srcportend='67' dstportstart='68' dstportend='68'/></rule>\n",
        );
        if is_ipv6_present(isolation) {
            for icmp_type in [133u8, 134, 135, 136] {
                let _ = writeln!(
                    xml,
                    "  <rule action='accept' direction='inout' priority='150'><icmpv6 type='{icmp_type}'/></rule>"
                );
            }
        }
        write_tcp_allow_pair(
            &mut xml,
            isolation.proxy_address.ip(),
            isolation.proxy_address.port(),
            200,
        );
        for (idx, addr) in isolation.extra_allowed_tcp.iter().enumerate() {
            let prio = 220 + u16::try_from(idx).unwrap_or(0);
            write_tcp_allow_pair(&mut xml, addr.ip(), addr.port(), prio);
        }
        for (idx, dns) in isolation.dns_servers.iter().enumerate() {
            let prio = 260 + u16::try_from(idx * 2).unwrap_or(0);
            write_dns_allow_pairs(&mut xml, *dns, prio);
        }
        xml.push_str("  <rule action='drop' direction='inout' priority='1000'><all/></rule>\n");
        xml.push_str("</filter>\n");
        Ok(xml)
    }

    pub(crate) async fn undefine_filter_with(
        connection_uri: &str,
        virsh_executable: &str,
        runner: &dyn CommandRunner,
        filter_name: &str,
    ) -> Result<(), RuntimeError> {
        if !filter_name.starts_with("gatehouse-nwf-") || !is_valid_identifier(filter_name) {
            return Err(RuntimeError::invalid(
                "nwfilter",
                "refusing to undefine unmanaged nwfilter",
            ));
        }
        let args = virsh_args(connection_uri, &["nwfilter-undefine", filter_name]);
        let output = runner
            .run(virsh_executable, &args, None, NWFILTER_TIMEOUT)
            .await?;
        if output.is_success() || is_missing_nwfilter(&output.stderr) {
            Ok(())
        } else {
            Err(RuntimeError::Backend(
                "virsh nwfilter-undefine was rejected".to_owned(),
            ))
        }
    }
}

#[async_trait]
impl NetworkEnforcer for LibvirtNwFilterEnforcer {
    async fn verify(&self) -> Result<EnforcerStatus, RuntimeError> {
        if !self.is_enabled {
            self.verified.store(false, Ordering::SeqCst);
            return Ok(EnforcerStatus {
                is_verified: false,
                backend: "libvirt-nwfilter".to_owned(),
                detail: "libvirt.network_isolation_enabled is false".to_owned(),
            });
        }
        let args = virsh_args(&self.connection_uri, &["nwfilter-list"]);
        let output = self
            .runner
            .run(&self.virsh_executable, &args, None, NWFILTER_TIMEOUT)
            .await;
        let (is_verified, detail) = match output {
            Ok(out) if out.is_success() => (true, "libvirt nwfilter verified".to_owned()),
            Ok(out) => (
                false,
                format!(
                    "virsh nwfilter-list failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
            ),
            Err(error) => (false, error.to_string()),
        };
        self.verified.store(is_verified, Ordering::SeqCst);
        Ok(EnforcerStatus {
            is_verified,
            backend: "libvirt-nwfilter".to_owned(),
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
        if !self.is_verified() {
            return Err(RuntimeError::Unsupported(
                "libvirt nwfilter enforcer is not verified",
            ));
        }
        let EnforcementTarget::LibvirtDomain { filter_name, .. } = target else {
            return Err(RuntimeError::Unsupported(
                "libvirt nwfilter enforcer only targets libvirt domains",
            ));
        };
        let xml = Self::build_filter_xml(filter_name, isolation)?;
        let filter_path = self.state_directory.join(format!("{filter_name}.xml"));
        tokio::fs::write(&filter_path, xml.as_bytes())
            .await
            .map_err(|error| RuntimeError::io("write libvirt nwfilter XML", error))?;
        let path_str = filter_path
            .to_str()
            .ok_or_else(|| RuntimeError::invalid("nwfilter", "XML path must be UTF-8"))?;
        let args = virsh_args(&self.connection_uri, &["nwfilter-define", path_str]);
        let output = self
            .runner
            .run(&self.virsh_executable, &args, None, NWFILTER_TIMEOUT)
            .await;
        let _ = tokio::fs::remove_file(&filter_path).await;
        let output = output?;
        if !output.is_success() {
            return Err(RuntimeError::Backend(
                "virsh nwfilter-define was rejected".to_owned(),
            ));
        }
        Ok(AppliedRuleHandle {
            handle_id: filter_name.clone(),
        })
    }

    async fn remove(&self, handle_id: &str) -> Result<(), RuntimeError> {
        Self::undefine_filter_with(
            &self.connection_uri,
            &self.virsh_executable,
            self.runner.as_ref(),
            handle_id,
        )
        .await
    }
}

fn write_tcp_allow_pair(xml: &mut String, ip: IpAddr, port: u16, priority: u16) {
    let tag = match ip {
        IpAddr::V4(_) => "tcp",
        IpAddr::V6(_) => "tcp-ipv6",
    };
    let _ = writeln!(
        xml,
        "  <rule action='accept' direction='out' priority='{priority}'><{tag} dstipaddr='{ip}' dstportstart='{port}' dstportend='{port}'/></rule>"
    );
    let _ = writeln!(
        xml,
        "  <rule action='accept' direction='in' priority='{priority}'><{tag} srcipaddr='{ip}' srcportstart='{port}' srcportend='{port}' state='ESTABLISHED,RELATED'/></rule>"
    );
}

fn write_dns_allow_pairs(xml: &mut String, ip: IpAddr, priority: u16) {
    let (udp_tag, tcp_tag) = match ip {
        IpAddr::V4(_) => ("udp", "tcp"),
        IpAddr::V6(_) => ("udp-ipv6", "tcp-ipv6"),
    };
    for (offset, tag) in [(0u16, udp_tag), (1u16, tcp_tag)] {
        let p = priority + offset;
        let _ = writeln!(
            xml,
            "  <rule action='accept' direction='out' priority='{p}'><{tag} dstipaddr='{ip}' dstportstart='53' dstportend='53'/></rule>"
        );
        let _ = writeln!(
            xml,
            "  <rule action='accept' direction='in' priority='{p}'><{tag} srcipaddr='{ip}' srcportstart='53' srcportend='53' state='ESTABLISHED,RELATED'/></rule>"
        );
    }
}

fn is_ipv6_present(isolation: &NetworkIsolationSpec) -> bool {
    isolation.proxy_address.is_ipv6()
        || isolation
            .extra_allowed_tcp
            .iter()
            .any(std::net::SocketAddr::is_ipv6)
        || isolation.dns_servers.iter().any(IpAddr::is_ipv6)
}

fn is_missing_nwfilter(stderr: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    text.contains("network filter not found") || text.contains("not found")
}
