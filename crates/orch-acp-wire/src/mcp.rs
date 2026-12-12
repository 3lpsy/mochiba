use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpEnvEntry {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpHeaderEntry {
    pub name: String,
    pub value: String,
}

/// Typed MCP server declaration delivered over private ACP stdin handshakes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum AcpMcpServer {
    Stdio {
        name: String,
        command: String,
        args: Vec<String>,
        env: Vec<AcpEnvEntry>,
    },
    Http {
        name: String,
        url: String,
        headers: Vec<AcpHeaderEntry>,
    },
    Sse {
        name: String,
        url: String,
        headers: Vec<AcpHeaderEntry>,
    },
}
