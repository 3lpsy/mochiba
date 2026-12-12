use thiserror::Error;

#[derive(Debug, Error)]
pub enum McpError {
    #[error("invalid MCP request or configuration: {0}")]
    Invalid(String),
    #[error("MCP authentication or authorization failed")]
    Unauthorized,
    #[error("MCP frame exceeded size limit")]
    FrameTooLarge,
    #[error("MCP upstream unavailable: {0}")]
    Upstream(String),
    #[error("I/O error during {context}: {source}")]
    Io {
        context: &'static str,
        #[source]
        source: std::io::Error,
    },
}

impl McpError {
    pub fn io(context: &'static str, source: std::io::Error) -> Self {
        Self::Io { context, source }
    }
}
