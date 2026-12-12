use gatehouse_webui_api::{CredentialMetadata, CredentialRecord, Delivery};
use gatehouse_wire::{
    CredentialOwner, CredentialPurpose, ExternalMcpServer, ExternalMcpTransport,
    McpEnvCredentialBinding, McpHeaderCredentialBinding,
};

use super::draft::{EnvRow, HeaderRow, McpServerDraft, TransportKind};
use super::validation::{format_target, matching_mcp_credentials};

#[test]
fn draft_roundtrips_stdio_and_http_servers() {
    let stdio = ExternalMcpServer {
        id: "git-mcp".into(),
        name: "Git MCP".into(),
        description: "Local git tools".into(),
        transport: ExternalMcpTransport::Stdio {
            command: "/usr/local/bin/git-mcp".into(),
            args: vec!["--read-only".into()],
        },
        env_credentials: vec![McpEnvCredentialBinding {
            env_name: "GIT_API_TOKEN".into(),
            credential_id: "cred-git".into(),
        }],
        header_credentials: Vec::new(),
        enabled: true,
        approved: true,
        allowed_tools: vec!["git_status".into(), "git_log".into()],
        denied_tools: vec!["git_log".into()],
        timeout_seconds: 45,
    };
    let draft = McpServerDraft::from_server(&stdio);
    assert_eq!(draft.to_server().unwrap(), stdio);
    assert!(!draft.is_approval_invalidated(&stdio));

    let http = ExternalMcpServer {
        id: "linear-mcp".into(),
        name: "Linear".into(),
        description: String::new(),
        transport: ExternalMcpTransport::StreamableHttp {
            url: "https://mcp.linear.app/v1".into(),
        },
        env_credentials: Vec::new(),
        header_credentials: vec![McpHeaderCredentialBinding {
            header_name: "Authorization".into(),
            credential_id: "cred-linear".into(),
            value_prefix: Some("Bearer ".into()),
        }],
        enabled: true,
        approved: false,
        allowed_tools: Vec::new(),
        denied_tools: vec!["delete_issue".into()],
        timeout_seconds: 30,
    };
    let http_draft = McpServerDraft::from_server(&http);
    assert_eq!(http_draft.to_server().unwrap(), http);
    assert_eq!(format_target(&http.transport), "mcp.linear.app");
}

#[test]
fn validation_rejects_reserved_id_ssrf_and_bad_paths() {
    let mut draft = McpServerDraft::default_new();
    draft.id = "mochiba".into();
    draft.name = "Conflict".into();
    draft.url = "http://169.254.169.254/latest".into();
    let issues = draft.validate_inline();
    assert!(issues.iter().any(|i| i.contains("reserved")));
    assert!(issues.iter().any(|i| i.contains("HTTPS")));
    assert!(draft.to_server().is_err());

    draft.id = "new".into();
    let new_issues = draft.validate_inline();
    assert!(new_issues.iter().any(|i| i.contains("reserved")));

    draft.id = "bad-stdio".into();
    draft.transport_kind = TransportKind::Stdio;
    draft.command = "relative/bin".into();
    draft.env_rows = vec![EnvRow {
        env_name: "LD_PRELOAD".into(),
        credential_id: "cred-1".into(),
    }];
    let issues = draft.validate_inline();
    assert!(issues.iter().any(|i| i.contains("absolute")));
    assert!(issues.iter().any(|i| i.contains("reserved")));
}

#[test]
fn editing_transport_or_bindings_invalidates_approval() {
    let original = ExternalMcpServer {
        id: "linear-mcp".into(),
        name: "Linear".into(),
        description: String::new(),
        transport: ExternalMcpTransport::StreamableHttp {
            url: "https://mcp.linear.app/v1".into(),
        },
        env_credentials: Vec::new(),
        header_credentials: Vec::new(),
        enabled: true,
        approved: true,
        allowed_tools: Vec::new(),
        denied_tools: Vec::new(),
        timeout_seconds: 30,
    };
    let mut draft = McpServerDraft::from_server(&original);
    draft.description = "Updated description only".into();
    assert!(!draft.is_approval_invalidated(&original));

    draft.url = "https://mcp.linear.app/v2".into();
    assert!(draft.is_approval_invalidated(&original));

    let mut binding_draft = McpServerDraft::from_server(&original);
    binding_draft.header_rows.push(HeaderRow {
        header_name: "Authorization".into(),
        value_prefix: "Bearer ".into(),
        credential_id: "cred-1".into(),
    });
    assert!(binding_draft.is_approval_invalidated(&original));

    // Widening tool allowlist or shrinking denylist also invalidates approval.
    let mut filtered_orig = original.clone();
    filtered_orig.allowed_tools = vec!["read_issue".into()];
    filtered_orig.denied_tools = vec!["delete_issue".into()];
    let mut widened_allow = McpServerDraft::from_server(&filtered_orig);
    widened_allow.allowed_tools_text = "read_issue\nwrite_issue".into();
    assert!(widened_allow.is_approval_invalidated(&filtered_orig));
    let mut shrunk_deny = McpServerDraft::from_server(&filtered_orig);
    shrunk_deny.denied_tools_text = String::new();
    assert!(shrunk_deny.is_approval_invalidated(&filtered_orig));
}

#[test]
fn matching_mcp_credentials_filters_by_purpose_and_recipient() {
    let record =
        |id: &str, purpose: CredentialPurpose, recipient: &str, active: bool| CredentialRecord {
            source: None,
            revision: 1,
            version: 1,
            metadata: CredentialMetadata {
                git: None,
                ai: None,
                id: id.into(),
                label: id.into(),
                owner: CredentialOwner::Server,
                is_active: active,
                allowed_profiles: Vec::new(),
                allowed_harnesses: Vec::new(),
                allowed_environment_names: Vec::new(),
                allowed_deliveries: vec![Delivery {
                    purpose,
                    recipient: recipient.into(),
                }],
            },
        };
    let records = vec![
        record(
            "match",
            CredentialPurpose::McpServer,
            "mcp:linear-mcp",
            true,
        ),
        record(
            "wrong-server",
            CredentialPurpose::McpServer,
            "mcp:other",
            true,
        ),
        record(
            "wrong-purpose",
            CredentialPurpose::HarnessEnvironment,
            "mcp:linear-mcp",
            true,
        ),
        record(
            "inactive",
            CredentialPurpose::McpServer,
            "mcp:linear-mcp",
            false,
        ),
    ];
    let matched = matching_mcp_credentials(&records, "linear-mcp");
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].metadata.id, "match");
}
