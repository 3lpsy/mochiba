use gatehouse_wire::{
    ExternalMcpServer, ExternalMcpTransport, McpEnvCredentialBinding, McpHeaderCredentialBinding,
};

use crate::data::common::{
    SAMPLE_MCP_GIT_CREDENTIAL_ID, SAMPLE_MCP_LINEAR_CREDENTIAL_ID, Versioned,
};

pub fn mcp_servers(populated: bool) -> Vec<Versioned<ExternalMcpServer>> {
    if !populated {
        return Vec::new();
    }
    vec![
        Versioned {
            revision: 2,
            value: ExternalMcpServer {
                id: "git-mcp".to_owned(),
                name: "Git Repository Tools".to_owned(),
                description: "Read-only repository inspection over stdio.".to_owned(),
                transport: ExternalMcpTransport::Stdio {
                    command: "/usr/local/bin/mcp-server-git".to_owned(),
                    args: vec!["--read-only".to_owned()],
                },
                env_credentials: vec![McpEnvCredentialBinding {
                    env_name: "GIT_MCP_TOKEN".to_owned(),
                    credential_id: SAMPLE_MCP_GIT_CREDENTIAL_ID.to_owned(),
                }],
                header_credentials: Vec::new(),
                enabled: true,
                approved: true,
                allowed_tools: vec![
                    "git_status".to_owned(),
                    "git_diff".to_owned(),
                    "git_log".to_owned(),
                ],
                denied_tools: vec!["git_push".to_owned()],
                timeout_seconds: 30,
            },
        },
        Versioned {
            revision: 3,
            value: ExternalMcpServer {
                id: "linear-mcp".to_owned(),
                name: "Linear Issues".to_owned(),
                description: "Issue search and triage over Streamable HTTP.".to_owned(),
                transport: ExternalMcpTransport::StreamableHttp {
                    url: "https://mcp.linear.app/v1".to_owned(),
                },
                env_credentials: Vec::new(),
                header_credentials: vec![McpHeaderCredentialBinding {
                    header_name: "Authorization".to_owned(),
                    credential_id: SAMPLE_MCP_LINEAR_CREDENTIAL_ID.to_owned(),
                    value_prefix: Some("Bearer ".to_owned()),
                }],
                enabled: true,
                approved: true,
                allowed_tools: vec!["search_issues".to_owned(), "get_issue".to_owned()],
                denied_tools: vec!["delete_issue".to_owned()],
                timeout_seconds: 45,
            },
        },
        Versioned {
            revision: 1,
            value: ExternalMcpServer {
                id: "metrics-mcp".to_owned(),
                name: "Metrics Explorer".to_owned(),
                description: "Draft SSE telemetry server awaiting approval.".to_owned(),
                transport: ExternalMcpTransport::Sse {
                    url: "https://metrics.example.com/mcp/sse".to_owned(),
                },
                env_credentials: Vec::new(),
                header_credentials: Vec::new(),
                enabled: true,
                approved: false,
                allowed_tools: Vec::new(),
                denied_tools: vec!["drop_series".to_owned()],
                timeout_seconds: 20,
            },
        },
    ]
}
