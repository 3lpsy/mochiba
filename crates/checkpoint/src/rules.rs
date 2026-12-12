use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureRules {
    pub excludes: Vec<String>,
    pub honor_gitignore: bool,
    pub max_file_bytes: u64,
    pub max_snapshot_bytes: u64,
}
impl CaptureRules {
    pub fn is_valid(&self) -> bool {
        self.max_file_bytes > 0
            && self.max_file_bytes <= self.max_snapshot_bytes
            && self.excludes.len() <= 256
            && self.excludes.iter().all(|pattern| {
                !pattern.is_empty()
                    && pattern.len() <= 1024
                    && !pattern.starts_with('/')
                    && !pattern.chars().any(char::is_control)
                    && !pattern.split('/').any(|p| p == "..")
            })
    }
}
