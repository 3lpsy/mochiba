use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::ValidationErrors;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HarnessKind {
    Acp,
    Antigravity,
    Claude,
    Codex,
    OpenCode,
}

impl HarnessKind {
    pub const ALL: [Self; 5] = [
        Self::Claude,
        Self::Codex,
        Self::OpenCode,
        Self::Antigravity,
        Self::Acp,
    ];
}

impl fmt::Display for HarnessKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Acp => "acp",
            Self::Antigravity => "antigravity",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
        })
    }
}

impl FromStr for HarnessKind {
    type Err = ValidationErrors;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "acp" => Ok(Self::Acp),
            "antigravity" => Ok(Self::Antigravity),
            "claude" => Ok(Self::Claude),
            "codex" => Ok(Self::Codex),
            "opencode" | "open-code" => Ok(Self::OpenCode),
            _ => Err(ValidationErrors::one(
                "harness",
                "unsupported",
                "is not a supported harness",
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionAction {
    Terminal,
    BrowseFiles,
    CreateFiles,
    WriteFiles,
    DeleteFiles,
    Start,
    SendInput,
    Observe,
    RespondApproval,
    Interrupt,
    Terminate,
}

impl SessionAction {
    /// The serialized name, for a log field or a span attribute.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::BrowseFiles => "browse_files",
            Self::CreateFiles => "create_files",
            Self::WriteFiles => "write_files",
            Self::DeleteFiles => "delete_files",
            Self::Start => "start",
            Self::SendInput => "send_input",
            Self::Observe => "observe",
            Self::RespondApproval => "respond_approval",
            Self::Interrupt => "interrupt",
            Self::Terminate => "terminate",
        }
    }
}
