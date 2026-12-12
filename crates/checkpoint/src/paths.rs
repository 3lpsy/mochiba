pub fn is_protected_workspace_name(name: &str) -> bool {
    matches!(
        name,
        ".control"
            | ".gatehouse-workspaces"
            | ".ssh"
            | ".aws"
            | ".azure"
            | ".claude"
            | ".codex"
            | ".opencode"
            | ".gemini"
            | ".config"
            | ".env"
            | ".git"
            | ".npmrc"
            | ".netrc"
            | ".mcp.json"
    ) || name.starts_with(".env.")
}

pub fn is_checkpoint_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && path.split('/').count() <= 64
        && path.split('/').all(|part| {
            !part.is_empty()
                && !matches!(part, "." | "..")
                && !part.contains('\\')
                && !part.chars().any(char::is_control)
                && !is_protected_workspace_name(part)
                && !part.starts_with(".gatehouse-history-")
        })
}
