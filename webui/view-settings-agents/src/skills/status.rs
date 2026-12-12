use gatehouse_webui_api::CredentialRecord;
use gatehouse_wire::{
    AssetFetchStatus, AssetKind, AssetPlacement, AssetRefreshPolicy, CachedSkill,
    CredentialPurpose, SkillDefinition, SkillSource,
};

pub(crate) fn asset_kind_tag(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Skill => "Skill",
        AssetKind::Instruction => "Instruction",
        AssetKind::Command => "Command",
        AssetKind::Agent => "Agent",
        AssetKind::Configuration => "Config",
        AssetKind::Mcp => "MCP",
        AssetKind::Plugin => "Plugin",
    }
}

pub(crate) fn asset_kind_name(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Skill => "Skill",
        AssetKind::Instruction => "Instruction",
        AssetKind::Command => "Command",
        AssetKind::Agent => "Agent",
        AssetKind::Configuration => "Configuration",
        AssetKind::Mcp => "MCP",
        AssetKind::Plugin => "Plugin",
    }
}

pub(crate) fn asset_kind_value(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Skill => "skill",
        AssetKind::Instruction => "instruction",
        AssetKind::Command => "command",
        AssetKind::Agent => "agent",
        AssetKind::Configuration => "configuration",
        AssetKind::Mcp => "mcp",
        AssetKind::Plugin => "plugin",
    }
}

pub(crate) fn asset_kind_from_value(value: &str) -> AssetKind {
    match value {
        "instruction" => AssetKind::Instruction,
        "command" => AssetKind::Command,
        "agent" => AssetKind::Agent,
        "configuration" => AssetKind::Configuration,
        "mcp" => AssetKind::Mcp,
        "plugin" => AssetKind::Plugin,
        _ => AssetKind::Skill,
    }
}

pub(crate) fn source_label(source: &SkillSource) -> &'static str {
    match source {
        SkillSource::Inline { .. } => "Written content",
        SkillSource::Url { .. } => "Remote URL",
        SkillSource::Git { .. } => "Git repository",
        SkillSource::Archive { .. } => "Archive",
        SkillSource::Oci { .. } => "OCI artifact",
    }
}

pub(crate) fn source_detail(source: &SkillSource) -> String {
    match source {
        SkillSource::Inline { .. } => "Written content".to_owned(),
        SkillSource::Url { url } => url.clone(),
        SkillSource::Git {
            repository,
            revision,
            path,
        } if path.is_empty() => format!("{repository}\n{revision}"),
        SkillSource::Git {
            repository,
            revision,
            path,
        } => format!("{repository}\n{revision} · {path}"),
        SkillSource::Archive { url, path } if path.is_empty() => url.clone(),
        SkillSource::Archive { url, path } => format!("{url}\n{path}"),
        SkillSource::Oci { reference, path } if path.is_empty() => reference.clone(),
        SkillSource::Oci { reference, path } => format!("{reference}\n{path}"),
    }
}

pub(crate) fn refresh_policy_tag(policy: AssetRefreshPolicy) -> &'static str {
    match policy {
        AssetRefreshPolicy::Manual => "Manual",
        AssetRefreshPolicy::OnAttach => "On attach",
    }
}

pub(crate) fn refresh_policy_long(policy: AssetRefreshPolicy) -> &'static str {
    match policy {
        AssetRefreshPolicy::Manual => "Manual",
        AssetRefreshPolicy::OnAttach => "Refetch on attach",
    }
}

pub(crate) fn placement_label(placement: AssetPlacement) -> &'static str {
    match placement {
        AssetPlacement::Harness => "Harness skills",
        AssetPlacement::Home => "Harness home",
        AssetPlacement::Workspace => "Workspace",
    }
}

pub(crate) fn destination_label(definition: &SkillDefinition) -> String {
    match &definition.target {
        Some(target) if !target.is_empty() => {
            format!("{}: {target}", placement_label(definition.placement))
        }
        _ => placement_label(definition.placement).to_owned(),
    }
}

pub(crate) fn short_sha256(sha256: &str) -> &str {
    sha256.get(..12).unwrap_or(sha256)
}

/// Formats a Unix timestamp in deterministic UTC `YYYY-MM-DD HH:MM UTC`.
pub(crate) fn format_timestamp_utc(unix_secs: u64) -> String {
    if unix_secs == 0 {
        return "Never".to_owned();
    }
    let Ok(days) = i64::try_from(unix_secs / 86_400) else {
        return "Unavailable".to_owned();
    };
    let secs_of_day = unix_secs % 86_400;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = u64::try_from(z.rem_euclid(146_097)).unwrap_or(0);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = i64::try_from(yoe).unwrap_or(0) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
}

pub(crate) fn fetch_status_summary(status: &AssetFetchStatus) -> (bool, String) {
    match status {
        AssetFetchStatus::Ok => (true, "Verified".to_owned()),
        AssetFetchStatus::Failed { code, .. } => (false, format!("Failed: {code}")),
    }
}

pub(crate) fn fetch_status_detail(status: &AssetFetchStatus) -> String {
    match status {
        AssetFetchStatus::Ok => "Verified".to_owned(),
        AssetFetchStatus::Failed {
            attempted_at,
            code,
            message,
        } => {
            format!(
                "Failed ({code}) at {}: {message}",
                format_timestamp_utc(*attempted_at)
            )
        }
    }
}

pub(crate) fn cached_file_count(skill: &CachedSkill) -> usize {
    if !skill.file_digests.is_empty() {
        skill.file_digests.len()
    } else if !skill.files.is_empty() {
        skill.files.len()
    } else {
        usize::from(!skill.content.is_empty())
    }
}

pub(crate) fn total_cached_bytes(skill: &CachedSkill) -> u64 {
    if !skill.file_digests.is_empty() {
        skill.file_digests.values().map(|f| f.size_bytes).sum()
    } else if !skill.files.is_empty() {
        skill.files.values().map(|bytes| bytes.len() as u64).sum()
    } else {
        skill.content.len() as u64
    }
}

pub(crate) fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1_048_576 {
        format!("{}.{} KiB", bytes / 1024, ((bytes % 1024) * 10) / 1024)
    } else {
        format!(
            "{}.{} MiB",
            bytes / 1_048_576,
            ((bytes % 1_048_576) * 10) / 1_048_576
        )
    }
}

pub(crate) fn file_count_label(count: usize) -> String {
    if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{count} files")
    }
}

/// Returns all `AssetFetch` recipients for an eligible non-Git, non-AI `ASSET_AUTH` credential.
pub(crate) fn asset_fetch_recipients(record: &CredentialRecord) -> Vec<&str> {
    if record.metadata.git.is_some()
        || record.metadata.ai.is_some()
        || !record
            .metadata
            .allowed_environment_names
            .iter()
            .any(|name| name == "ASSET_AUTH")
    {
        return Vec::new();
    }
    record
        .metadata
        .allowed_deliveries
        .iter()
        .filter(|delivery| delivery.purpose == CredentialPurpose::AssetFetch)
        .map(|delivery| delivery.recipient.as_str())
        .collect()
}

pub(crate) fn credential_label(
    credentials: Option<&[CredentialRecord]>,
    credential_id: Option<&str>,
) -> String {
    let Some(id) = credential_id else {
        return "None (public)".to_owned();
    };
    credentials
        .and_then(|rows| rows.iter().find(|row| row.metadata.id == id))
        .map_or_else(
            || id.to_owned(),
            |found| format!("{} ({id})", found.metadata.label),
        )
}
