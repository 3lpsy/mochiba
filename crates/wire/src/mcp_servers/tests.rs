use std::collections::BTreeSet;
use std::net::IpAddr;
use std::str::FromStr;

use crate::{
    AcpAgentDescriptor, ActorId, CredentialPurpose, EnsureValid, ExecutionTarget,
    ExternalMcpServer, ExternalMcpTransport, HarnessKind, HarnessOptions, McpEnvCredentialBinding,
    McpHeaderCredentialBinding, ProfileId, SessionAction, SessionId, SessionIdentity,
    StartSessionRequest, canonical_ip, ensure_external_mcp_url_safe, is_public_ip,
    is_reserved_mcp_env_name, is_reserved_runtime_env_name, is_valid_mcp_server_id,
    mcp_header_env_name,
};

fn sample_stdio_server() -> ExternalMcpServer {
    ExternalMcpServer {
        id: "git-mcp".into(),
        name: "Git MCP".into(),
        description: "Local git helper".into(),
        transport: ExternalMcpTransport::Stdio {
            command: "/usr/local/bin/git-mcp".into(),
            args: vec!["--read-only".into()],
        },
        env_credentials: vec![McpEnvCredentialBinding {
            env_name: "GITHUB_TOKEN".into(),
            credential_id: "cred_gh".into(),
        }],
        header_credentials: Vec::new(),
        enabled: true,
        approved: true,
        allowed_tools: vec!["git_status".into(), "git_diff".into()],
        denied_tools: vec!["git_push".into()],
        timeout_seconds: 30,
    }
}

fn sample_http_server() -> ExternalMcpServer {
    ExternalMcpServer {
        id: "linear-mcp".into(),
        name: "Linear MCP".into(),
        description: String::new(),
        transport: ExternalMcpTransport::StreamableHttp {
            url: "https://mcp.linear.example.com/mcp".into(),
        },
        env_credentials: Vec::new(),
        header_credentials: vec![McpHeaderCredentialBinding {
            header_name: "Authorization".into(),
            credential_id: "cred_linear".into(),
            value_prefix: Some("Bearer ".into()),
        }],
        enabled: true,
        approved: false,
        allowed_tools: Vec::new(),
        denied_tools: Vec::new(),
        timeout_seconds: 45,
    }
}

#[test]
fn accepts_valid_stdio_and_http_servers_including_overlapping_tool_filters() {
    let mut stdio = sample_stdio_server();
    // Overlapping allowed_tools and denied_tools is valid on wire (denied takes precedence at runtime).
    stdio.denied_tools.push("git_diff".into());
    assert!(stdio.ensure_valid().is_ok());
    assert!(sample_http_server().ensure_valid().is_ok());
}

#[test]
fn rejects_reserved_id_and_invalid_slugs() {
    for bad_id in ["mochiba", "", "-bad", "_bad", "BadCase", "a/b", "a b"] {
        let mut s = sample_stdio_server();
        s.id = bad_id.into();
        assert!(
            s.ensure_valid().is_err(),
            "expected failure for id={bad_id}"
        );
    }
}

#[test]
fn rejects_unsafe_stdio_commands_and_bounded_args() {
    for bad_cmd in [
        "",
        "git-mcp",
        "/usr/bin/../sh",
        "/usr/bin/./sh",
        "/usr/bin//sh",
        "/usr/bin/git mcp",
        "/usr/bin/sh\n",
    ] {
        let mut s = sample_stdio_server();
        s.transport = ExternalMcpTransport::Stdio {
            command: bad_cmd.into(),
            args: Vec::new(),
        };
        assert!(
            s.ensure_valid().is_err(),
            "expected failure for command={bad_cmd:?}"
        );
    }

    let mut too_many_args = sample_stdio_server();
    too_many_args.transport = ExternalMcpTransport::Stdio {
        command: "/usr/bin/tool".into(),
        args: vec!["a".into(); 65],
    };
    assert!(too_many_args.ensure_valid().is_err());
}

#[test]
fn rejects_mismatched_credential_bindings_reserved_env_and_forbidden_headers() {
    let mut env_on_http = sample_http_server();
    env_on_http.env_credentials.push(McpEnvCredentialBinding {
        env_name: "TOKEN".into(),
        credential_id: "cred_1".into(),
    });
    assert!(env_on_http.ensure_valid().is_err());

    let mut hdr_on_stdio = sample_stdio_server();
    hdr_on_stdio
        .header_credentials
        .push(McpHeaderCredentialBinding {
            header_name: "Authorization".into(),
            credential_id: "cred_1".into(),
            value_prefix: None,
        });
    assert!(hdr_on_stdio.ensure_valid().is_err());

    for reserved in [
        "LD_PRELOAD",
        "ANTHROPIC_API_KEY",
        "MOCHIBA_MCP_TOKEN",
        "MOCHIBA_EXT_MCP_FOO",
        "PATH",
        "HOME",
        "HARNESS_AUTH_FILE",
    ] {
        let mut s = sample_stdio_server();
        s.env_credentials = vec![McpEnvCredentialBinding {
            env_name: reserved.into(),
            credential_id: "cred_1".into(),
        }];
        assert!(
            s.ensure_valid().is_err(),
            "expected reserved env rejection for {reserved}"
        );
    }

    for bad_header in [
        "Host",
        "Content-Length",
        "Transfer-Encoding",
        "Connection",
        "X-Bad\r\nInject",
        "X-Space Header",
    ] {
        let mut s = sample_http_server();
        s.header_credentials = vec![McpHeaderCredentialBinding {
            header_name: bad_header.into(),
            credential_id: "cred_1".into(),
            value_prefix: None,
        }];
        assert!(
            s.ensure_valid().is_err(),
            "expected bad header rejection for {bad_header:?}"
        );
    }
}

#[test]
fn rejects_duplicate_tools_excessive_lists_and_bad_timeouts() {
    let mut dup_tools = sample_stdio_server();
    dup_tools.allowed_tools = vec!["tool_a".into(), "tool_a".into()];
    assert!(dup_tools.ensure_valid().is_err());

    let mut too_many_tools = sample_stdio_server();
    too_many_tools.denied_tools = (0..257).map(|i| format!("tool_{i}")).collect();
    assert!(too_many_tools.ensure_valid().is_err());

    for timeout in [0, 301] {
        let mut s = sample_stdio_server();
        s.timeout_seconds = timeout;
        assert!(s.ensure_valid().is_err());
    }
}

#[test]
fn ssrf_validation_rejects_private_loopback_metadata_and_non_https_urls() {
    for bad_url in [
        "http://mcp.example.com/mcp",
        "https://user:pass@mcp.example.com/mcp",
        "https://mcp.example.com/mcp#frag",
        "https://localhost/mcp",
        "https://sub.localhost/mcp",
        "https://service.local/mcp",
        "https://db.internal/mcp",
        "https://127.0.0.1/mcp",
        "https://10.0.0.1/mcp",
        "https://172.16.0.1/mcp",
        "https://192.168.1.1/mcp",
        "https://169.254.169.254/latest/meta-data",
        "https://100.64.0.1/mcp",
        "https://192.0.0.1/mcp",
        "https://198.18.0.1/mcp",
        "https://[::1]/mcp",
        "https://[fc00::1]/mcp",
        "https://[fe80::1]/mcp",
        "https://[2001:db8::1]/mcp",
        "https://[::ffff:127.0.0.1]/mcp",
        "https://[::ffff:169.254.169.254]/mcp",
    ] {
        assert!(
            ensure_external_mcp_url_safe(bad_url).is_err(),
            "expected SSRF rejection for {bad_url}"
        );
    }

    assert!(ensure_external_mcp_url_safe("https://mcp.example.com/v1").is_ok());
    assert!(ensure_external_mcp_url_safe("https://1.1.1.1/mcp").is_ok());
    assert!(ensure_external_mcp_url_safe("https://[2606:4700:4700::1111]/mcp").is_ok());

    let mapped: IpAddr = "::ffff:10.0.0.1".parse().unwrap();
    assert_eq!(canonical_ip(mapped), "10.0.0.1".parse::<IpAddr>().unwrap());
    assert!(!is_public_ip(mapped));
    assert!(is_public_ip("8.8.8.8".parse().unwrap()));
}

#[test]
fn header_env_name_is_deterministic_upper_snake() {
    assert_eq!(
        mcp_header_env_name("Authorization"),
        "MCP_HEADER_AUTHORIZATION"
    );
    assert_eq!(mcp_header_env_name("X-Api-Key"), "MCP_HEADER_X_API_KEY");
}

#[test]
fn acp_harness_kind_and_start_request_invariants() {
    assert_eq!(HarnessKind::from_str("acp").unwrap(), HarnessKind::Acp);
    assert_eq!(HarnessKind::Acp.to_string(), "acp");
    assert!(HarnessKind::ALL.contains(&HarnessKind::Acp));

    let desc = AcpAgentDescriptor {
        id: "cursor-agent".into(),
        label: "Cursor Agent".into(),
    };
    assert!(desc.ensure_valid().is_ok());
    let bad_desc = AcpAgentDescriptor {
        id: "BadAgent".into(),
        label: "Bad".into(),
    };
    assert!(bad_desc.ensure_valid().is_err());

    let mut req = StartSessionRequest {
        session_id: SessionId::new(),
        owner_id: ActorId::new(),
        profile_id: ProfileId::new(),
        harness: HarnessKind::Acp,
        workspace: "/workspace/demo".into(),
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        options: HarnessOptions::default(),
        assets: Vec::new(),
        allowed_actions: BTreeSet::from([SessionAction::Start]),
    };
    // HarnessKind::Acp without acp_agent_id must fail.
    assert!(req.ensure_valid().is_err());

    req.options.acp_agent_id = Some("cursor-agent".into());
    assert!(req.ensure_valid().is_ok());

    // Non-ACP harness with acp_agent_id set must fail.
    req.harness = HarnessKind::Claude;
    assert!(req.ensure_valid().is_err());

    // CredentialPurpose::McpServer serializes as snake_case.
    assert_eq!(
        serde_json::to_string(&CredentialPurpose::McpServer).unwrap(),
        "\"mcp_server\""
    );
}

#[test]
fn rejects_trailing_dot_urls_reserved_new_id_and_colliding_header_env_names() {
    assert!(!is_valid_mcp_server_id("new"));
    assert!(ensure_external_mcp_url_safe("https://mcp.example.com./mcp").is_err());
    assert!(ensure_external_mcp_url_safe("https://.mcp.example.com/mcp").is_err());

    let mut colliding = sample_http_server();
    colliding.header_credentials = vec![
        McpHeaderCredentialBinding {
            header_name: "X-Api-Key".into(),
            credential_id: "cred_1".into(),
            value_prefix: None,
        },
        McpHeaderCredentialBinding {
            header_name: "X_Api_Key".into(),
            credential_id: "cred_2".into(),
            value_prefix: None,
        },
    ];
    assert!(colliding.ensure_valid().is_err());

    assert!(is_reserved_runtime_env_name("LD_PRELOAD"));
    assert!(is_reserved_runtime_env_name("MOCHIBA_MCP_TOKEN"));
    assert!(!is_reserved_runtime_env_name("ANTHROPIC_API_KEY"));
    assert!(is_reserved_mcp_env_name("ANTHROPIC_API_KEY"));
}
