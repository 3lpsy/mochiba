/// A branch or tag path accepted as a single Git refname component sequence.
pub fn is_git_ref(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value.starts_with(['-', '/', '.'])
        && !value.ends_with(['.', '/'])
        && !value.contains("..")
        && !value.contains("@{")
        && value != "@"
        && !value
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "~^:?*[\\".contains(c))
        && value
            .split('/')
            .all(|s| !s.is_empty() && !s.starts_with('.') && s.strip_suffix(".lock").is_none())
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitWorktree {
    pub pool: String,
    pub branch: String,
}
