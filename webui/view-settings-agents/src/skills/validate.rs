use gatehouse_wire::{AssetKind, AssetPlacement};

/// Derives an ASCII `[A-Za-z0-9_-]` asset ID slug from a display name.
pub(crate) fn slugify_asset_id(name: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if matches!(ch, '_' | '-') {
            if !out.is_empty() && !prev_sep {
                out.push(ch);
                prev_sep = true;
            }
        } else if !out.is_empty() && !prev_sep {
            out.push('-');
            prev_sep = true;
        }
        if out.len() >= 128 {
            break;
        }
    }
    while out.ends_with(['-', '_']) {
        out.pop();
    }
    out
}

pub(crate) fn is_valid_asset_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

pub(crate) fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) fn is_valid_relative_path(value: &str) -> bool {
    if value.trim().is_empty()
        || value.len() > 2048
        || value.contains('\0')
        || value.contains('\\')
        || value.starts_with('/')
        || value.ends_with('/')
    {
        return false;
    }
    value
        .split('/')
        .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

pub(crate) fn validate_destination(
    kind: AssetKind,
    placement: AssetPlacement,
    target: &str,
) -> Result<(AssetPlacement, Option<String>), String> {
    let trimmed = target.trim();
    if kind == AssetKind::Skill {
        if trimmed.is_empty() {
            return Ok((AssetPlacement::Harness, None));
        }
        return is_valid_relative_path(trimmed)
            .then(|| (AssetPlacement::Harness, Some(trimmed.to_owned())))
            .ok_or_else(|| "Enter a clean relative target path.".to_owned());
    }
    let resolved = if placement == AssetPlacement::Workspace {
        AssetPlacement::Workspace
    } else {
        AssetPlacement::Home
    };
    is_valid_relative_path(trimmed)
        .then(|| (resolved, Some(trimmed.to_owned())))
        .ok_or_else(|| "Enter a clean relative destination path.".to_owned())
}

pub(crate) fn validate_sha256(is_remote: bool, raw: &str) -> Result<Option<String>, String> {
    let trimmed = raw.trim();
    if !is_remote || trimmed.is_empty() {
        return Ok(None);
    }
    is_valid_sha256_hex(trimmed)
        .then(|| Some(trimmed.to_ascii_lowercase()))
        .ok_or_else(|| "Expected SHA-256 must be a 64-character hex digest.".to_owned())
}

pub(crate) fn build_skill_source(
    source_kind: &str,
    url: &str,
    revision: &str,
    path: &str,
    content: &str,
) -> gatehouse_wire::SkillSource {
    use gatehouse_wire::SkillSource;
    match source_kind {
        "url" => SkillSource::Url {
            url: url.trim().to_owned(),
        },
        "git" => SkillSource::Git {
            repository: url.trim().to_owned(),
            revision: revision.trim().to_owned(),
            path: path.trim().to_owned(),
        },
        "archive" => SkillSource::Archive {
            url: url.trim().to_owned(),
            path: path.trim().to_owned(),
        },
        "oci" => SkillSource::Oci {
            reference: url.trim().to_owned(),
            path: path.trim().to_owned(),
        },
        _ => SkillSource::Inline {
            content: content.to_owned(),
        },
    }
}

pub(crate) fn unpack_skill_source(
    source: &gatehouse_wire::SkillSource,
) -> (String, String, String, String, String) {
    use gatehouse_wire::SkillSource;
    match source {
        SkillSource::Inline { content } => (
            "inline".into(),
            content.clone(),
            String::new(),
            "main".into(),
            String::new(),
        ),
        SkillSource::Url { url } => (
            "url".into(),
            String::new(),
            url.clone(),
            "main".into(),
            String::new(),
        ),
        SkillSource::Git {
            repository,
            revision,
            path,
        } => (
            "git".into(),
            String::new(),
            repository.clone(),
            revision.clone(),
            path.clone(),
        ),
        SkillSource::Archive { url, path } => (
            "archive".into(),
            String::new(),
            url.clone(),
            "main".into(),
            path.clone(),
        ),
        SkillSource::Oci { reference, path } => (
            "oci".into(),
            String::new(),
            reference.clone(),
            "main".into(),
            path.clone(),
        ),
    }
}
