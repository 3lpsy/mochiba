use std::collections::{BTreeMap, BTreeSet};

use deployer::{Bootstrap, DeployError};
use uuid::Uuid;

use super::args::{ENGINE_LABEL, LEASE_LABEL, MANAGED_BY_LABEL, MANAGED_BY_VALUE};
use crate::config::ContainerEngine;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InspectedContainer {
    pub id: String,
    pub labels: BTreeMap<String, String>,
}

pub(crate) fn parse_container_id(stdout: &[u8]) -> Result<String, DeployError> {
    let id = std::str::from_utf8(stdout)
        .map_err(|_| DeployError::Unavailable)?
        .trim();
    if is_valid_container_id(id) {
        Ok(id.to_owned())
    } else {
        Err(DeployError::Unavailable)
    }
}

pub(crate) fn parse_inspected_container(stdout: &[u8]) -> Result<InspectedContainer, DeployError> {
    let text = std::str::from_utf8(stdout)
        .map_err(|_| DeployError::Unavailable)?
        .trim();
    let (container_id, raw_labels) = text.split_once('\t').ok_or(DeployError::Unavailable)?;
    if !is_valid_container_id(container_id) {
        return Err(DeployError::Unavailable);
    }
    let labels: Option<BTreeMap<String, String>> =
        serde_json::from_str(raw_labels).map_err(|_| DeployError::Unavailable)?;
    Ok(InspectedContainer {
        id: container_id.to_owned(),
        labels: labels.unwrap_or_default(),
    })
}

pub(crate) fn is_matching_managed_labels(
    labels: &BTreeMap<String, String>,
    id: Uuid,
    engine: ContainerEngine,
) -> bool {
    labels.get(MANAGED_BY_LABEL).map(String::as_str) == Some(MANAGED_BY_VALUE)
        && labels
            .get(LEASE_LABEL)
            .is_some_and(|value| value == &id.to_string())
        && labels.get(ENGINE_LABEL).map(String::as_str) == Some(engine.label_value())
}

pub(crate) fn parse_managed_list(
    engine: ContainerEngine,
    stdout: &[u8],
) -> Result<BTreeSet<Uuid>, DeployError> {
    let text = std::str::from_utf8(stdout).map_err(|_| DeployError::Unavailable)?;
    let expected_engine = engine.label_value();
    let mut ids = BTreeSet::new();
    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split('\t');
        let (Some(name), Some(lease), Some(managed_by), Some(engine_val), None) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            continue;
        };
        if managed_by != MANAGED_BY_VALUE || engine_val != expected_engine {
            continue;
        }
        if let Some(id) = Bootstrap::parse_machine_name(name)
            && lease == id.to_string()
        {
            ids.insert(id);
        }
    }
    Ok(ids)
}

pub(crate) fn is_missing_container(stderr: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    text.contains("no such container")
        || text.contains("no such object")
        || text.contains("no container with name or id")
        || text.contains("container not found")
}

pub(crate) fn is_name_conflict(stderr: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    text.contains("is already in use")
        || text.contains("already exists")
        || text.contains("name is in use")
}

fn is_valid_container_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}
