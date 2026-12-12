use gatehouse_webui_api::CredentialRecord;
use gatehouse_wire::{CredentialPurpose, ForgeKind, GitCredentialKind};

pub(crate) const PUBLISH_KINDS: [(ForgeKind, &str); 4] = [
    (ForgeKind::Github, "GitHub"),
    (ForgeKind::Forgejo, "Forgejo / Gitea"),
    (ForgeKind::Gitlab, "GitLab"),
    (ForgeKind::Git, "Generic HTTPS Git"),
];

pub(crate) fn kind_id(kind: ForgeKind) -> &'static str {
    match kind {
        ForgeKind::Forgejo => "forgejo",
        ForgeKind::Gitlab => "gitlab",
        ForgeKind::Git => "git",
        _ => "github",
    }
}

pub(crate) fn parse_kind(value: &str) -> ForgeKind {
    match value {
        "forgejo" => ForgeKind::Forgejo,
        "gitlab" => ForgeKind::Gitlab,
        "git" => ForgeKind::Git,
        _ => ForgeKind::Github,
    }
}

pub(crate) fn default_api_base(kind: ForgeKind) -> &'static str {
    match kind {
        ForgeKind::Github => "https://api.github.com",
        ForgeKind::Gitlab => "https://gitlab.com/api/v4",
        _ => "",
    }
}

pub(crate) fn is_git_credential(record: &CredentialRecord) -> bool {
    let meta = &record.metadata;
    if !meta.is_active || meta.ai.is_some() {
        return false;
    }
    if let Some(git) = &meta.git {
        return git.kind == GitCredentialKind::HttpsToken;
    }
    meta.allowed_deliveries
        .iter()
        .any(|d| d.purpose == CredentialPurpose::GitHosting)
}

/// Defense-in-depth check ensuring rendered `<a href>` values only use `https://` or `http://`.
pub(crate) fn is_safe_http_url(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}
