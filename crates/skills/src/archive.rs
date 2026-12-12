use std::time::Duration;

use gatehouse_wire::{AssetKind, SkillDefinition, SkillSource};
use mochiba_state::{RemoteAssetFetchPolicy, ServerError};
use orch_runtime::SecretString;

use crate::{
    fetch::{FetchFailure, FetchedAsset},
    http::fetch_url,
    source_url::{ensure_url, git_archive_url},
    tar_extract::{ExtractOptions, extract_gzip},
    validation::single_file_locator,
};

pub(crate) async fn fetch_git(
    policy: &RemoteAssetFetchPolicy,
    definition: &SkillDefinition,
    bearer_token: Option<&SecretString>,
    timeout: Duration,
) -> Result<FetchedAsset, FetchFailure> {
    let SkillSource::Git {
        repository,
        revision,
        path,
    } = &definition.source
    else {
        return Err(FetchFailure::new(
            ServerError::Invalid,
            "invalid_source",
            "Expected Git source",
        ));
    };
    let archive_url = git_archive_url(repository, revision, path, policy).map_err(|_| {
        FetchFailure::new(
            ServerError::Invalid,
            "invalid_git_source",
            "Git repository or revision violates policy",
        )
    })?;
    let bytes = fetch_url(
        policy,
        &archive_url,
        bearer_token,
        policy.max_archive_bytes,
        timeout,
    )
    .await?;
    let selected = normalize_git_subpath(definition.kind, path);
    let options = ExtractOptions {
        strip_top_dir: true,
        require_skill_md: definition.kind == AssetKind::Skill,
        single_file_key: single_file_locator(definition).map_err(|_| {
            FetchFailure::new(
                ServerError::Invalid,
                "invalid_target",
                "Invalid target path",
            )
        })?,
    };
    let files = tokio::task::spawn_blocking(gatehouse_trace_context::in_current_context_blocking(
        move || extract_gzip(&bytes, &selected, &options),
    ))
    .await
    .map_err(|_| {
        FetchFailure::new(
            ServerError::AssetRefreshFailed,
            "extract_failed",
            "Archive extraction task failed",
        )
    })??;
    Ok(FetchedAsset {
        files,
        resolved_revision: Some(revision.clone()),
    })
}

pub(crate) async fn fetch_archive(
    policy: &RemoteAssetFetchPolicy,
    definition: &SkillDefinition,
    bearer_token: Option<&SecretString>,
    timeout: Duration,
) -> Result<FetchedAsset, FetchFailure> {
    let SkillSource::Archive { url, path } = &definition.source else {
        return Err(FetchFailure::new(
            ServerError::Invalid,
            "invalid_source",
            "Expected Archive source",
        ));
    };
    let archive_url = ensure_url(url, policy).map_err(|_| {
        FetchFailure::new(
            ServerError::Invalid,
            "invalid_url",
            "Archive URL violates fetch policy",
        )
    })?;
    let bytes = fetch_url(
        policy,
        &archive_url,
        bearer_token,
        policy.max_archive_bytes,
        timeout,
    )
    .await?;
    let selected = path.trim_matches('/').to_owned();
    let options = ExtractOptions {
        strip_top_dir: false,
        require_skill_md: definition.kind == AssetKind::Skill,
        single_file_key: single_file_locator(definition).map_err(|_| {
            FetchFailure::new(
                ServerError::Invalid,
                "invalid_target",
                "Invalid target path",
            )
        })?,
    };
    let files = tokio::task::spawn_blocking(gatehouse_trace_context::in_current_context_blocking(
        move || extract_gzip(&bytes, &selected, &options),
    ))
    .await
    .map_err(|_| {
        FetchFailure::new(
            ServerError::AssetRefreshFailed,
            "extract_failed",
            "Archive extraction task failed",
        )
    })??;
    Ok(FetchedAsset {
        files,
        resolved_revision: None,
    })
}

fn normalize_git_subpath(kind: AssetKind, path: &str) -> String {
    if kind == AssetKind::Skill {
        if path == "SKILL.md" {
            return String::new();
        }
        return path.strip_suffix("/SKILL.md").unwrap_or(path).to_owned();
    }
    path.trim_matches('/').to_owned()
}
