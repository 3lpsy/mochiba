use std::net::IpAddr;
use std::path::{Path, PathBuf};

use orch_runtime::{NetworkIsolationSpec, RuntimeError};

use super::nftables::is_ipv6_present;
use super::runner::FirewallCommandRunner;

pub(super) async fn verify(
    runner: &dyn FirewallCommandRunner,
    binary: &Path,
) -> Result<(bool, String), RuntimeError> {
    let args = vec!["-L".to_owned(), "INPUT".to_owned(), "-n".to_owned()];
    let output = runner.run(binary, &args, None).await?;
    if !output.is_success {
        return Ok((
            false,
            format!("iptables probe failed: {}", output.stderr.trim()),
        ));
    }
    // Fail closed unless ip6tables can also enforce IPv6 default-deny rules on dual-stack hosts.
    let v6_bin = sibling_ip6tables(binary);
    let v6_output = runner.run(&v6_bin, &args, None).await?;
    if !v6_output.is_success {
        return Ok((
            false,
            format!("ip6tables probe failed: {}", v6_output.stderr.trim()),
        ));
    }
    Ok((true, "iptables and ip6tables verified".to_owned()))
}

pub(super) async fn apply(
    runner: &dyn FirewallCommandRunner,
    binary: &Path,
    iface: &str,
    chain: &str,
    isolation: &NetworkIsolationSpec,
) -> Result<(), RuntimeError> {
    apply_family(runner, binary, iface, chain, isolation, false).await?;
    // Always enforce an ip6tables default-DROP chain even on IPv4-only specs to block IPv6 bypass.
    let v6_bin = sibling_ip6tables(binary);
    if let Err(error) = apply_family(runner, &v6_bin, iface, chain, isolation, true).await {
        let _ = remove_family(runner, binary, iface, chain).await;
        return Err(error);
    }
    Ok(())
}

pub(super) async fn remove(
    runner: &dyn FirewallCommandRunner,
    binary: &Path,
    iface: &str,
    chain: &str,
) -> Result<(), RuntimeError> {
    remove_family(runner, binary, iface, chain).await?;
    let v6_bin = sibling_ip6tables(binary);
    // Ignore missing ip6tables binary or chain during idempotent cleanup.
    let _ = remove_family(runner, &v6_bin, iface, chain).await;
    Ok(())
}

async fn apply_family(
    runner: &dyn FirewallCommandRunner,
    binary: &Path,
    iface: &str,
    chain: &str,
    isolation: &NetworkIsolationSpec,
    is_v6: bool,
) -> Result<(), RuntimeError> {
    // Create or flush the dedicated session chain idempotently.
    let _ = runner.run(binary, &s(&["-N", chain]), None).await?;
    run_checked(runner, binary, &s(&["-F", chain])).await?;
    if !is_v6 || is_ipv6_present(isolation) {
        run_checked(
            runner,
            binary,
            &s(&[
                "-A",
                chain,
                "-m",
                "conntrack",
                "--ctstate",
                "ESTABLISHED,RELATED",
                "-j",
                "ACCEPT",
            ]),
        )
        .await?;
    }
    if is_v6 && is_ipv6_present(isolation) {
        for nd_type in ["133", "134", "135", "136"] {
            run_checked(
                runner,
                binary,
                &s(&[
                    "-A",
                    chain,
                    "-p",
                    "ipv6-icmp",
                    "--icmpv6-type",
                    nd_type,
                    "-j",
                    "ACCEPT",
                ]),
            )
            .await?;
        }
    }
    if isolation.proxy_address.is_ipv6() == is_v6 {
        allow_tcp(
            runner,
            binary,
            chain,
            isolation.proxy_address.ip(),
            isolation.proxy_address.port(),
        )
        .await?;
    }
    for addr in &isolation.extra_allowed_tcp {
        if addr.is_ipv6() == is_v6 {
            allow_tcp(runner, binary, chain, addr.ip(), addr.port()).await?;
        }
    }
    for dns in &isolation.dns_servers {
        if dns.is_ipv6() == is_v6 {
            for proto in ["udp", "tcp"] {
                run_checked(
                    runner,
                    binary,
                    &[
                        "-A".to_owned(),
                        chain.to_owned(),
                        "-d".to_owned(),
                        dns.to_string(),
                        "-p".to_owned(),
                        proto.to_owned(),
                        "--dport".to_owned(),
                        "53".to_owned(),
                        "-j".to_owned(),
                        "ACCEPT".to_owned(),
                    ],
                )
                .await?;
            }
        }
    }
    run_checked(runner, binary, &s(&["-A", chain, "-j", "DROP"])).await?;
    for base in ["INPUT", "FORWARD"] {
        run_checked(
            runner,
            binary,
            &s(&["-I", base, "1", "-i", iface, "-j", chain]),
        )
        .await?;
    }
    Ok(())
}

async fn allow_tcp(
    runner: &dyn FirewallCommandRunner,
    binary: &Path,
    chain: &str,
    ip: IpAddr,
    port: u16,
) -> Result<(), RuntimeError> {
    run_checked(
        runner,
        binary,
        &[
            "-A".to_owned(),
            chain.to_owned(),
            "-d".to_owned(),
            ip.to_string(),
            "-p".to_owned(),
            "tcp".to_owned(),
            "--dport".to_owned(),
            port.to_string(),
            "-j".to_owned(),
            "ACCEPT".to_owned(),
        ],
    )
    .await
}

async fn remove_family(
    runner: &dyn FirewallCommandRunner,
    binary: &Path,
    iface: &str,
    chain: &str,
) -> Result<(), RuntimeError> {
    for base in ["INPUT", "FORWARD"] {
        let _ = runner
            .run(binary, &s(&["-D", base, "-i", iface, "-j", chain]), None)
            .await;
    }
    let _ = runner.run(binary, &s(&["-F", chain]), None).await;
    let _ = runner.run(binary, &s(&["-X", chain]), None).await;
    Ok(())
}

async fn run_checked(
    runner: &dyn FirewallCommandRunner,
    binary: &Path,
    args: &[String],
) -> Result<(), RuntimeError> {
    let output = runner.run(binary, args, None).await?;
    if !output.is_success {
        return Err(RuntimeError::Backend(format!(
            "iptables command failed: {}",
            output.stderr.trim()
        )));
    }
    Ok(())
}

fn sibling_ip6tables(binary: &Path) -> PathBuf {
    let name = binary
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("iptables");
    let replaced = if name.contains("iptables") {
        name.replacen("iptables", "ip6tables", 1)
    } else {
        "ip6tables".to_owned()
    };
    match binary.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(replaced),
        _ => PathBuf::from(replaced),
    }
}

fn s(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| (*v).to_owned()).collect()
}
