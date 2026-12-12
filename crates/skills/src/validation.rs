use std::path::{Component, Path};

use gatehouse_wire::{AssetKind, AssetPlacement, AssetRefreshPolicy, SkillDefinition, SkillSource};
use mochiba_state::{RemoteAssetFetchPolicy, ServerError};

use crate::{
    blobs::is_sha256_hex,
    source_url::{ensure_url, git_archive_url, parse_oci_reference},
};

pub(crate) fn ensure_definition(
    value: &SkillDefinition,
    policy: &RemoteAssetFetchPolicy,
) -> Result<(), ServerError> {
    mochiba_state::service::ensure_name(&value.id)?;
    if value.name.trim().is_empty()
        || value.name.len() > 128
        || value.name.chars().any(char::is_control)
    {
        return Err(ServerError::Invalid);
    }
    ensure_placement_and_target(value)?;
    if let Some(expected) = &value.expected_sha256
        && !is_sha256_hex(expected)
    {
        return Err(ServerError::Invalid);
    }
    if let Some(credential_id) = &value.credential_id {
        if !value.source.is_remote() {
            return Err(ServerError::Invalid);
        }
        mochiba_state::service::ensure_name(credential_id)?;
    }
    if value.kind == AssetKind::Plugin {
        if !value.is_approved {
            return Err(ServerError::Invalid);
        }
        if value.source.is_remote()
            && value.refresh_policy == AssetRefreshPolicy::OnAttach
            && value.expected_sha256.is_none()
        {
            return Err(ServerError::Invalid);
        }
    }
    match &value.source {
        SkillSource::Inline { content } => ensure_inline_content(value.kind, content),
        SkillSource::Url { url } => {
            ensure_url(url, policy)?;
            Ok(())
        }
        SkillSource::Archive { url, path } => {
            ensure_url(url, policy)?;
            ensure_optional_subpath(path)
        }
        SkillSource::Git {
            repository,
            revision,
            path,
        } => {
            git_archive_url(repository, revision, path, policy)?;
            Ok(())
        }
        SkillSource::Oci { reference, path } => {
            parse_oci_reference(reference, policy)?;
            ensure_optional_subpath(path)
        }
    }
}

pub(crate) fn ensure_skill_content(content: &str) -> Result<(), ServerError> {
    if content.trim().is_empty()
        || content.len() > gatehouse_wire::MAX_ASSET_BYTES
        || content.contains('\0')
    {
        return Err(ServerError::Invalid);
    }
    Ok(())
}

fn ensure_inline_content(kind: AssetKind, content: &str) -> Result<(), ServerError> {
    if kind == AssetKind::Skill {
        return ensure_skill_content(content);
    }
    if content.is_empty()
        || content.len() > gatehouse_wire::MAX_ASSET_BYTES
        || content.contains('\0')
    {
        return Err(ServerError::Invalid);
    }
    Ok(())
}

fn ensure_placement_and_target(value: &SkillDefinition) -> Result<(), ServerError> {
    if value.kind == AssetKind::Skill {
        if let Some(target) = &value.target {
            ensure_relative_path(target)?;
        }
        return Ok(());
    }
    if value.placement == AssetPlacement::Harness {
        return Err(ServerError::Invalid);
    }
    let Some(target) = &value.target else {
        return Err(ServerError::Invalid);
    };
    ensure_relative_path(target)
}

pub(crate) fn ensure_relative_path(value: &str) -> Result<(), ServerError> {
    if value.trim().is_empty()
        || value.len() > 2048
        || value.contains('\0')
        || value.contains('\\')
        || value.starts_with('/')
        || value.ends_with('/')
    {
        return Err(ServerError::Invalid);
    }
    let path = Path::new(value);
    if path.is_absolute()
        || path.components().any(|component| {
            !matches!(component, Component::Normal(_))
                || component
                    .as_os_str()
                    .to_str()
                    .is_none_or(|part| part.is_empty() || part == ".")
        })
    {
        return Err(ServerError::Invalid);
    }
    Ok(())
}

pub(crate) fn ensure_optional_subpath(path: &str) -> Result<(), ServerError> {
    if path.is_empty() {
        return Ok(());
    }
    ensure_relative_path(path)
}

/// Canonical single-file locator for a definition when the source yields one payload.
pub(crate) fn single_file_locator(definition: &SkillDefinition) -> Result<String, ServerError> {
    if definition.kind == AssetKind::Skill {
        Ok("SKILL.md".into())
    } else {
        definition.target.clone().ok_or(ServerError::Invalid)
    }
}
