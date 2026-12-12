use std::{collections::BTreeMap, time::Duration};

use gatehouse_wire::{AssetKind, SkillDefinition, SkillSource};
use mochiba_state::{RemoteAssetFetchPolicy, ServerError};
use orch_runtime::SecretString;

use crate::{
    http::fetch_url,
    source_url::ensure_url,
    validation::{ensure_skill_content, single_file_locator},
};

/// Fixed sanitized failure metadata stored in `AssetFetchStatus::Failed`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FetchFailure {
    pub status: ServerError,
    pub code: &'static str,
    pub message: &'static str,
}

// Fixed text only, so a unit's closing line may carry it.
impl std::fmt::Display for FetchFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl FetchFailure {
    pub(crate) const fn new(
        status: ServerError,
        code: &'static str,
        message: &'static str,
    ) -> Self {
        Self {
            status,
            code,
            message,
        }
    }
}

pub(crate) struct FetchedAsset {
    pub files: BTreeMap<String, Vec<u8>>,
    pub resolved_revision: Option<String>,
}

pub(crate) async fn fetch_source(
    policy: &RemoteAssetFetchPolicy,
    definition: &SkillDefinition,
    bearer_token: Option<&SecretString>,
    timeout: Duration,
) -> Result<FetchedAsset, FetchFailure> {
    match &definition.source {
        SkillSource::Inline { content } => {
            let locator = single_file_locator(definition).map_err(|_| {
                FetchFailure::new(
                    ServerError::Invalid,
                    "invalid_target",
                    "Invalid target path",
                )
            })?;
            Ok(FetchedAsset {
                files: [(locator, content.as_bytes().to_vec())].into(),
                resolved_revision: None,
            })
        }
        SkillSource::Url { url } => {
            let parsed = ensure_url(url, policy).map_err(|_| {
                FetchFailure::new(
                    ServerError::Invalid,
                    "invalid_url",
                    "Remote URL violates fetch policy",
                )
            })?;
            let bytes = fetch_url(
                policy,
                &parsed,
                bearer_token,
                policy.max_asset_bytes,
                timeout,
            )
            .await?;
            if definition.kind == AssetKind::Skill {
                let text = std::str::from_utf8(&bytes).map_err(|_| {
                    FetchFailure::new(
                        ServerError::Invalid,
                        "invalid_content",
                        "Skill payload must be valid UTF-8",
                    )
                })?;
                ensure_skill_content(text).map_err(|_| {
                    FetchFailure::new(
                        ServerError::Invalid,
                        "invalid_content",
                        "Skill payload is empty or contains NUL bytes",
                    )
                })?;
            }
            let locator = single_file_locator(definition).map_err(|_| {
                FetchFailure::new(
                    ServerError::Invalid,
                    "invalid_target",
                    "Invalid target path",
                )
            })?;
            Ok(FetchedAsset {
                files: [(locator, bytes)].into(),
                resolved_revision: None,
            })
        }
        SkillSource::Git { .. } => {
            crate::archive::fetch_git(policy, definition, bearer_token, timeout).await
        }
        SkillSource::Archive { .. } => {
            crate::archive::fetch_archive(policy, definition, bearer_token, timeout).await
        }
        SkillSource::Oci { .. } => {
            crate::oci::fetch_oci(policy, definition, bearer_token, timeout).await
        }
    }
}

pub(crate) fn ensure_success_status(status: reqwest::StatusCode) -> Result<(), FetchFailure> {
    if status.is_success() {
        return Ok(());
    }
    if status.is_redirection() {
        return Err(FetchFailure::new(
            ServerError::Invalid,
            "redirect_denied",
            "HTTP redirects are not allowed for remote assets",
        ));
    }
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(FetchFailure::new(
            ServerError::Forbidden,
            "auth_failed",
            "Upstream source rejected authorization",
        ));
    }
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(FetchFailure::new(
            ServerError::AssetRefreshFailed,
            "not_found",
            "Upstream asset was not found",
        ));
    }
    Err(FetchFailure::new(
        ServerError::AssetRefreshFailed,
        "http_error",
        "Upstream source returned an unsuccessful HTTP status",
    ))
}
