use serde::{Deserialize, Serialize};

pub fn is_git_oid(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|c| c.is_ascii_hexdigit())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum GitRange {
    Commit { id: String },
    Branch { base: String },
}
impl GitRange {
    fn is_valid(&self) -> bool {
        match self {
            Self::Commit { id } => is_git_oid(id),
            Self::Branch { base } => crate::is_git_ref(base),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum GitOperation {
    Head,
    History,
    Files {
        range: GitRange,
    },
    Patch {
        range: GitRange,
    },
    Stage,
    Unstage,
    Commit {
        head: String,
        index: String,
        message: String,
    },
    Export {
        head: String,
        offset: u64,
    },
}

impl GitOperation {
    pub fn is_write(&self) -> bool {
        matches!(
            self,
            Self::Head | Self::Stage | Self::Unstage | Self::Commit { .. } | Self::Export { .. }
        )
    }
    pub fn is_valid(&self, path: &str) -> bool {
        let needs_path = matches!(self, Self::Patch { .. } | Self::Stage | Self::Unstage);
        if needs_path == path.is_empty() {
            return false;
        }
        match self {
            Self::Files { range } | Self::Patch { range } => range.is_valid(),
            Self::Commit {
                head,
                index,
                message,
            } => {
                is_git_oid(head)
                    && is_git_oid(index)
                    && !message.trim().is_empty()
                    && message.len() <= 4096
                    && !message.contains('\0')
            }
            Self::Export { head, offset } => is_git_oid(head) && *offset < 64 * 1024 * 1024,
            _ => true,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitCommit {
    pub id: String,
    pub subject: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitFileStat {
    pub path: String,
    pub added: u32,
    pub removed: u32,
    #[serde(default)]
    pub is_binary: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GitResult {
    Head {
        head: String,
        branch: Option<String>,
        index: String,
    },
    History {
        commits: Vec<GitCommit>,
    },
    Files {
        paths: Vec<String>,
        is_truncated: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        stats: Vec<GitFileStat>,
    },
    Patch {
        patch: String,
        is_truncated: bool,
    },
    Updated,
    Export {
        data: String,
        total: u64,
    },
}
