//! The forge-ci bundle-harness request and results documents.

use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// Every case this harness can run, one per container engine.
pub const CASES: [&str; 2] = ["docker", "podman"];
const REQUEST_LIMIT: u64 = 64 * 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub schema: u32,
    pub bundle_root: PathBuf,
    pub work_root: PathBuf,
    pub results_path: PathBuf,
    pub inventory: Vec<String>,
}

impl Request {
    pub fn read(path: &Path) -> Result<Self, String> {
        let file = std::fs::File::open(path).map_err(|error| format!("open request: {error}"))?;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(
            &mut std::io::Read::take(file, REQUEST_LIMIT + 1),
            &mut bytes,
        )
        .map_err(|error| format!("read request: {error}"))?;
        if bytes.len() as u64 > REQUEST_LIMIT {
            return Err("harness request exceeds 64 KiB".into());
        }
        Self::parse(&bytes)
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let request: Self = serde_json::from_slice(bytes)
            .map_err(|error| format!("invalid harness request: {error}"))?;
        request.ensure_valid()?;
        Ok(request)
    }

    fn ensure_valid(&self) -> Result<(), String> {
        if self.schema != 1 {
            return Err("harness request schema 1 required".into());
        }
        if !is_plain_absolute(&self.bundle_root)
            || !is_plain_absolute(&self.work_root)
            || !is_plain_absolute(&self.results_path)
            || self.results_path.parent() != Some(self.work_root.as_path())
        {
            return Err("work root and a results file directly inside it required".into());
        }
        let mut seen = std::collections::BTreeSet::new();
        if self.inventory.is_empty()
            || !self
                .inventory
                .iter()
                .all(|case| CASES.contains(&case.as_str()) && seen.insert(case))
        {
            return Err(format!(
                "inventory must list distinct cases from {}",
                CASES.join(", ")
            ));
        }
        Ok(())
    }
}

fn is_plain_absolute(path: &Path) -> bool {
    path.is_absolute()
        && path
            .components()
            .all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
}

/// One case's verdict; a case passes only when its engine work and its cleanup both succeeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    pub is_passed: bool,
    pub is_cleaned: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Results {
    schema: u32,
    cases: Vec<CaseResult>,
    is_cleanup_complete: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct CaseResult {
    id: String,
    status: &'static str,
}

impl Results {
    pub fn new(outcomes: &[(String, Outcome)]) -> Self {
        Self {
            schema: 1,
            cases: outcomes
                .iter()
                .map(|(id, outcome)| CaseResult {
                    id: id.clone(),
                    status: if outcome.is_passed && outcome.is_cleaned {
                        "passed"
                    } else {
                        "failed"
                    },
                })
                .collect(),
            is_cleanup_complete: outcomes.iter().all(|(_, outcome)| outcome.is_cleaned),
        }
    }

    pub fn is_success(&self) -> bool {
        self.is_cleanup_complete && self.cases.iter().all(|case| case.status == "passed")
    }

    // The worker reads the file after this process exits, so it is written once and never replaced.
    pub fn write(&self, path: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec(self).map_err(|error| error.to_string())?;
        let mut file =
            std::fs::File::create_new(path).map_err(|error| format!("create results: {error}"))?;
        std::io::Write::write_all(&mut file, &bytes)
            .map_err(|error| format!("write results: {error}"))?;
        file.sync_all()
            .map_err(|error| format!("sync results: {error}"))
    }
}
