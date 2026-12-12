use serde::{Deserialize, Serialize};

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForgeKind {
    Github,
    Gitlab,
    Bitbucket,
    Azure,
    Forgejo,
    Git,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForgePermission {
    Read,
    Open,
    Review,
    Merge,
    Push,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    #[serde(default)]
    pub is_branch_review: bool,
    #[serde(default)]
    pub is_branch_merge: bool,
    pub number: u64,
    pub title: String,
    pub head: String,
    pub base: String,
    pub head_branch: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequests {
    pub permissions: std::collections::BTreeSet<ForgePermission>,
    pub items: Vec<PullRequest>,
    pub next: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ForgeAction {
    Open {
        head: String,
        base: String,
        title: String,
        body: String,
    },
    Comment {
        number: u64,
        head: String,
        body: String,
    },
    Approve {
        number: u64,
        head: String,
    },
    Merge {
        number: u64,
        head: String,
    },
    Push {
        branch: String,
        head: String,
    },
}
impl ForgeAction {
    pub fn permission(&self) -> ForgePermission {
        match self {
            Self::Open { .. } => ForgePermission::Open,
            Self::Comment { .. } | Self::Approve { .. } => ForgePermission::Review,
            Self::Merge { .. } => ForgePermission::Merge,
            Self::Push { .. } => ForgePermission::Push,
        }
    }
    pub fn is_valid(&self) -> bool {
        let body = |s: &str| s.len() <= 16_384 && !s.contains('\0');
        let review = |n: u64, h: &str| n > 0 && crate::is_git_oid(h);
        match self {
            Self::Open {
                head,
                base,
                title,
                body: text,
            } => {
                head != base
                    && crate::is_git_ref(head)
                    && crate::is_git_ref(base)
                    && !title.trim().is_empty()
                    && title.len() <= 256
                    && !title.chars().any(char::is_control)
                    && body(text)
            }
            Self::Comment {
                number,
                head,
                body: text,
            } => review(*number, head) && body(text) && !text.trim().is_empty(),
            Self::Approve { number, head } | Self::Merge { number, head } => review(*number, head),
            Self::Push { branch, head } => {
                crate::is_git_ref(branch)
                    && branch != "HEAD"
                    && !branch.starts_with("refs/")
                    && crate::is_git_oid(head)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForgeSubmission {
    pub request_id: crate::RequestId,
    pub action: ForgeAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewPatch {
    pub path: String,
    pub patch: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullReview {
    pub files: Vec<ReviewPatch>,
    pub next: Option<u32>,
}
