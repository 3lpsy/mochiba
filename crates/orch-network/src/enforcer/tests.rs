use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use orch_runtime::{NetworkIsolationSpec, RuntimeError};

use super::host::derive_chain_name;
use super::{
    EnforcementTarget, FirewallCommandOutput, FirewallCommandRunner, FirewallEngine,
    HostPacketEnforcer, NetworkEnforcer,
};

#[derive(Default)]
struct RecordedCall {
    program: String,
    args: Vec<String>,
    stdin: Option<String>,
}

struct MockRunner {
    calls: Mutex<Vec<RecordedCall>>,
    responses: Mutex<Vec<FirewallCommandOutput>>,
}

impl MockRunner {
    fn new(responses: Vec<FirewallCommandOutput>) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            responses: Mutex::new(responses),
        })
    }

    fn calls(&self) -> Vec<RecordedCall> {
        self.calls.lock().unwrap().drain(..).collect()
    }
}

#[async_trait]
impl FirewallCommandRunner for MockRunner {
    async fn run(
        &self,
        program: &Path,
        args: &[String],
        stdin_bytes: Option<&[u8]>,
    ) -> Result<FirewallCommandOutput, RuntimeError> {
        self.calls.lock().unwrap().push(RecordedCall {
            program: program.display().to_string(),
            args: args.to_vec(),
            stdin: stdin_bytes.map(|b| String::from_utf8_lossy(b).into_owned()),
        });
        let mut queue = self.responses.lock().unwrap();
        if queue.is_empty() {
            Ok(ok_out(""))
        } else {
            Ok(queue.remove(0))
        }
    }
}

fn ok_out(stdout: &str) -> FirewallCommandOutput {
    FirewallCommandOutput {
        status_code: Some(0),
        stdout: stdout.to_owned(),
        stderr: String::new(),
        is_success: true,
    }
}

fn fail_out(stderr: &str) -> FirewallCommandOutput {
    FirewallCommandOutput {
        status_code: Some(1),
        stdout: String::new(),
        stderr: stderr.to_owned(),
        is_success: false,
    }
}

#[test]
fn chain_names_hash_session_key_so_same_millisecond_uuidv7_sessions_never_collide() {
    let key_a = "gh-01960000000070008000000000000001";
    let key_b = "gh-01960000000070008000000000000002";
    let nft_a = derive_chain_name(FirewallEngine::Nftables, key_a);
    let nft_b = derive_chain_name(FirewallEngine::Nftables, key_b);
    assert_ne!(nft_a, nft_b);
    assert!(nft_a.starts_with("gh_") && nft_a.len() == 21);

    let ipt_a = derive_chain_name(FirewallEngine::Iptables, key_a);
    let ipt_b = derive_chain_name(FirewallEngine::Iptables, key_b);
    assert_ne!(ipt_a, ipt_b);
    assert!(ipt_a.starts_with("GH_") && ipt_a.len() == 21);
}

#[tokio::test]
async fn nftables_enforcer_applies_ipv6_ndp_dns_extra_tcp_and_removes_targeted_chains() {
    let chain = derive_chain_name(FirewallEngine::Nftables, "sess-01");
    let input_list = format!(
        "table inet gatehouse_isolation {{\n\tchain input {{\n\t\tiifname \"ghbr01\" jump {chain} comment \"{chain}\" # handle 11\n\t}}\n}}\n"
    );
    let forward_list = format!(
        "table inet gatehouse_isolation {{\n\tchain forward {{\n\t\tiifname \"ghbr01\" jump {chain} comment \"{chain}\" # handle 12\n\t}}\n}}\n"
    );
    let target_list = format!(
        "table inet gatehouse_isolation {{\n\tchain {chain} {{\n\t\tdrop # handle 13\n\t}}\n}}\n"
    );
    let runner = MockRunner::new(vec![
        ok_out(""),
        ok_out(""),
        ok_out(&input_list),
        ok_out(&forward_list),
        ok_out(&target_list),
        ok_out(""),
    ]);
    let enforcer = HostPacketEnforcer::with_runner(FirewallEngine::Nftables, None, runner.clone());
    assert!(!enforcer.is_verified());

    let status = enforcer.verify().await.unwrap();
    assert!(status.is_verified);
    assert!(enforcer.is_verified());

    let isolation = NetworkIsolationSpec {
        session_key: "sess-01".into(),
        proxy_address: SocketAddr::new(
            IpAddr::V6(Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 1)),
            8080,
        ),
        dns_servers: vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 53))],
        is_cluster_dns_allowed: false,
        extra_allowed_tcp: vec![SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 9)),
            8443,
        )],
    };
    let handle = enforcer
        .apply(
            &EnforcementTarget::ContainerBridge {
                bridge_name: "ghbr01".into(),
            },
            &isolation,
        )
        .await
        .unwrap();
    assert_eq!(handle.handle_id, format!("nft:{chain}:ghbr01"));

    enforcer.remove(&handle.handle_id).await.unwrap();

    let calls = runner.calls();
    assert_eq!(calls.len(), 6);
    assert_eq!(calls[0].program, "nft");
    // Verify remove lists only targeted chains, never dumping the entire table.
    assert_eq!(
        calls[2].args,
        [
            "-a",
            "list",
            "chain",
            "inet",
            "gatehouse_isolation",
            "input"
        ]
    );
    assert_eq!(
        calls[3].args,
        [
            "-a",
            "list",
            "chain",
            "inet",
            "gatehouse_isolation",
            "forward"
        ]
    );
    assert_eq!(
        calls[4].args,
        ["list", "chain", "inet", "gatehouse_isolation", &chain]
    );
    let apply_script = calls[1].stdin.as_deref().unwrap();
    assert!(apply_script.contains("ct state established,related accept"));
    assert!(apply_script.contains("nd-neighbor-solicit"));
    assert!(apply_script.contains("ip6 daddr fd00::1 tcp dport 8080 accept"));
    assert!(apply_script.contains("ip daddr 10.0.0.9 tcp dport 8443 accept"));
    assert!(apply_script.contains("ip daddr 10.0.0.53 udp dport 53 accept"));
    assert!(apply_script.contains("ip daddr 10.0.0.53 tcp dport 53 accept"));
    assert!(apply_script.contains(&format!("add rule inet gatehouse_isolation {chain} drop")));
    assert!(apply_script.contains(&format!("input iifname \"ghbr01\" jump {chain}")));
    assert!(apply_script.contains(&format!("forward iifname \"ghbr01\" jump {chain}")));

    let remove_script = calls[5].stdin.as_deref().unwrap();
    assert!(remove_script.contains("delete rule inet gatehouse_isolation input handle 11"));
    assert!(remove_script.contains("delete rule inet gatehouse_isolation forward handle 12"));
    assert!(remove_script.contains(&format!("delete chain inet gatehouse_isolation {chain}")));
}

#[tokio::test]
async fn iptables_enforcer_fails_closed_when_unverified_or_ip6tables_unavailable() {
    let runner = MockRunner::new(vec![fail_out("permission denied")]);
    let enforcer = HostPacketEnforcer::with_runner(FirewallEngine::Iptables, None, runner);
    let status = enforcer.verify().await.unwrap();
    assert!(!status.is_verified);
    assert!(!enforcer.is_verified());

    // Fail closed if iptables succeeds but ip6tables fails.
    let runner_no_v6 = MockRunner::new(vec![ok_out(""), fail_out("ip6tables not found")]);
    let enforcer_no_v6 =
        HostPacketEnforcer::with_runner(FirewallEngine::Iptables, None, runner_no_v6);
    let status_no_v6 = enforcer_no_v6.verify().await.unwrap();
    assert!(!status_no_v6.is_verified);
    assert!(!enforcer_no_v6.is_verified());

    let isolation = NetworkIsolationSpec {
        session_key: "sess-02".into(),
        proxy_address: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 1, 0, 1)), 8080),
        dns_servers: vec![],
        is_cluster_dns_allowed: false,
        extra_allowed_tcp: vec![],
    };
    assert!(matches!(
        enforcer
            .apply(
                &EnforcementTarget::TapInterface {
                    tap_name: "ghfc01".into(),
                },
                &isolation,
            )
            .await,
        Err(RuntimeError::Unsupported(_))
    ));

    let runner2 = MockRunner::new(vec![ok_out(""), ok_out("")]);
    let enforcer2 = HostPacketEnforcer::with_runner(FirewallEngine::Iptables, None, runner2);
    enforcer2.verify().await.unwrap();
    assert!(
        enforcer2
            .apply(
                &EnforcementTarget::TapInterface {
                    tap_name: "bad;rm -rf".into(),
                },
                &isolation,
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn iptables_enforcer_applies_ip6tables_drop_even_for_ipv4_only_specs() {
    let runner = MockRunner::new(vec![ok_out(""), ok_out("")]);
    let enforcer = HostPacketEnforcer::with_runner(FirewallEngine::Iptables, None, runner.clone());
    assert!(enforcer.verify().await.unwrap().is_verified);

    let isolation = NetworkIsolationSpec {
        session_key: "sess-03".into(),
        proxy_address: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(172, 20, 0, 1)), 9000),
        dns_servers: vec![],
        is_cluster_dns_allowed: false,
        extra_allowed_tcp: vec![],
    };
    let chain = derive_chain_name(FirewallEngine::Iptables, "sess-03");
    let handle = enforcer
        .apply(
            &EnforcementTarget::TapInterface {
                tap_name: "ghfc03".into(),
            },
            &isolation,
        )
        .await
        .unwrap();
    assert_eq!(handle.handle_id, format!("ipt:{chain}:ghfc03"));

    enforcer.remove(&handle.handle_id).await.unwrap();
    let calls = runner.calls();
    // IPv4 rules installed on iptables.
    assert!(
        calls
            .iter()
            .any(|c| c.program == "iptables" && c.args == ["-A", &chain, "-j", "DROP"])
    );
    assert!(calls.iter().any(|c| {
        c.program == "iptables" && c.args == ["-I", "INPUT", "1", "-i", "ghfc03", "-j", &chain]
    }));
    assert!(calls.iter().any(|c| {
        c.program == "iptables" && c.args == ["-I", "FORWARD", "1", "-i", "ghfc03", "-j", &chain]
    }));
    // IPv6 unconditional DROP installed on ip6tables even for an IPv4-only isolation spec.
    assert!(
        calls
            .iter()
            .any(|c| c.program == "ip6tables" && c.args == ["-A", &chain, "-j", "DROP"])
    );
    assert!(calls.iter().any(|c| {
        c.program == "ip6tables" && c.args == ["-I", "INPUT", "1", "-i", "ghfc03", "-j", &chain]
    }));
    assert!(calls.iter().any(|c| {
        c.program == "ip6tables" && c.args == ["-I", "FORWARD", "1", "-i", "ghfc03", "-j", &chain]
    }));
    assert!(
        !calls
            .iter()
            .any(|c| c.program == "ip6tables" && c.args.iter().any(|a| a == "ipv6-icmp"))
    );
    assert!(
        calls
            .iter()
            .any(|c| c.program == "iptables" && c.args == ["-X", &chain])
    );
    assert!(
        calls
            .iter()
            .any(|c| c.program == "ip6tables" && c.args == ["-X", &chain])
    );
}
