use std::fmt::Write as _;
use std::net::IpAddr;
use std::path::Path;

use orch_runtime::{NetworkIsolationSpec, RuntimeError};

use super::runner::FirewallCommandRunner;

pub(super) const NFT_TABLE: &str = "gatehouse_isolation";

pub(super) async fn verify(
    runner: &dyn FirewallCommandRunner,
    binary: &Path,
) -> Result<(bool, String), RuntimeError> {
    let args = vec!["list".to_owned(), "tables".to_owned()];
    let output = runner.run(binary, &args, None).await?;
    if output.is_success {
        Ok((true, "nftables verified".to_owned()))
    } else {
        Ok((
            false,
            format!("nftables probe failed: {}", output.stderr.trim()),
        ))
    }
}

pub(super) fn build_apply_script(
    iface: &str,
    chain: &str,
    isolation: &NetworkIsolationSpec,
) -> String {
    let mut script = String::new();
    let _ = writeln!(script, "add table inet {NFT_TABLE}");
    let _ = writeln!(
        script,
        "add chain inet {NFT_TABLE} input {{ type filter hook input priority -10; policy accept; }}"
    );
    let _ = writeln!(
        script,
        "add chain inet {NFT_TABLE} forward {{ type filter hook forward priority -10; policy accept; }}"
    );
    let _ = writeln!(script, "add chain inet {NFT_TABLE} {chain}");
    let _ = writeln!(script, "flush chain inet {NFT_TABLE} {chain}");
    let _ = writeln!(
        script,
        "add rule inet {NFT_TABLE} {chain} ct state established,related accept"
    );
    if is_ipv6_present(isolation) {
        let _ = writeln!(
            script,
            "add rule inet {NFT_TABLE} {chain} icmpv6 type {{ nd-neighbor-solicit, nd-neighbor-advert, nd-router-solicit, nd-router-advert }} accept"
        );
    }
    write_tcp_rule(
        &mut script,
        chain,
        isolation.proxy_address.ip(),
        isolation.proxy_address.port(),
    );
    for addr in &isolation.extra_allowed_tcp {
        write_tcp_rule(&mut script, chain, addr.ip(), addr.port());
    }
    for dns in &isolation.dns_servers {
        write_dns_rules(&mut script, chain, *dns);
    }
    let _ = writeln!(script, "add rule inet {NFT_TABLE} {chain} drop");
    let _ = writeln!(
        script,
        "add rule inet {NFT_TABLE} input iifname \"{iface}\" jump {chain} comment \"{chain}\""
    );
    let _ = writeln!(
        script,
        "add rule inet {NFT_TABLE} forward iifname \"{iface}\" jump {chain} comment \"{chain}\""
    );
    script
}

pub(super) async fn apply(
    runner: &dyn FirewallCommandRunner,
    binary: &Path,
    iface: &str,
    chain: &str,
    isolation: &NetworkIsolationSpec,
) -> Result<(), RuntimeError> {
    let script = build_apply_script(iface, chain, isolation);
    let args = vec!["-f".to_owned(), "-".to_owned()];
    let output = runner.run(binary, &args, Some(script.as_bytes())).await?;
    if !output.is_success {
        return Err(RuntimeError::Backend(format!(
            "nftables apply failed: {}",
            output.stderr.trim()
        )));
    }
    Ok(())
}

pub(super) async fn remove(
    runner: &dyn FirewallCommandRunner,
    binary: &Path,
    chain: &str,
) -> Result<(), RuntimeError> {
    let mut script = String::new();
    let marker = format!("comment \"{chain}\"");
    // List only the base hook chains and target chain so output stays bounded even with many sessions.
    for base_chain in ["input", "forward"] {
        let list_args = vec![
            "-a".to_owned(),
            "list".to_owned(),
            "chain".to_owned(),
            "inet".to_owned(),
            NFT_TABLE.to_owned(),
            base_chain.to_owned(),
        ];
        let listed = runner.run(binary, &list_args, None).await?;
        if !listed.is_success {
            continue;
        }
        for line in listed.stdout.lines() {
            let trimmed = line.trim();
            if trimmed.contains(&marker)
                && let Some(handle) = parse_nft_handle(trimmed)
            {
                let _ = writeln!(
                    script,
                    "delete rule inet {NFT_TABLE} {base_chain} handle {handle}"
                );
            }
        }
    }
    let target_args = vec![
        "list".to_owned(),
        "chain".to_owned(),
        "inet".to_owned(),
        NFT_TABLE.to_owned(),
        chain.to_owned(),
    ];
    let target = runner.run(binary, &target_args, None).await?;
    if target.is_success {
        let _ = writeln!(script, "flush chain inet {NFT_TABLE} {chain}");
        let _ = writeln!(script, "delete chain inet {NFT_TABLE} {chain}");
    }
    if script.is_empty() {
        return Ok(());
    }
    let args = vec!["-f".to_owned(), "-".to_owned()];
    let output = runner.run(binary, &args, Some(script.as_bytes())).await?;
    if !output.is_success {
        return Err(RuntimeError::Backend(format!(
            "nftables remove failed: {}",
            output.stderr.trim()
        )));
    }
    Ok(())
}

fn parse_nft_handle(line: &str) -> Option<u64> {
    let (_, rest) = line.rsplit_once("# handle ")?;
    rest.trim().parse::<u64>().ok()
}

fn write_tcp_rule(script: &mut String, chain: &str, ip: IpAddr, port: u16) {
    let family = match ip {
        IpAddr::V4(_) => "ip",
        IpAddr::V6(_) => "ip6",
    };
    let _ = writeln!(
        script,
        "add rule inet {NFT_TABLE} {chain} {family} daddr {ip} tcp dport {port} accept"
    );
}

fn write_dns_rules(script: &mut String, chain: &str, ip: IpAddr) {
    let family = match ip {
        IpAddr::V4(_) => "ip",
        IpAddr::V6(_) => "ip6",
    };
    for proto in ["udp", "tcp"] {
        let _ = writeln!(
            script,
            "add rule inet {NFT_TABLE} {chain} {family} daddr {ip} {proto} dport 53 accept"
        );
    }
}

pub(super) fn is_ipv6_present(isolation: &NetworkIsolationSpec) -> bool {
    isolation.proxy_address.is_ipv6()
        || isolation
            .extra_allowed_tcp
            .iter()
            .any(std::net::SocketAddr::is_ipv6)
        || isolation.dns_servers.iter().any(IpAddr::is_ipv6)
}
