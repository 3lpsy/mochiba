use crate::ImageReferenceError;

const MAX_REFERENCE_BYTES: usize = 512;

pub fn ensure_digest_pinned(reference: &str) -> Result<(), ImageReferenceError> {
    if reference.is_empty() || reference.len() > MAX_REFERENCE_BYTES {
        return Err(ImageReferenceError::InvalidName);
    }
    let (name, digest) = reference
        .split_once("@sha256:")
        .ok_or(ImageReferenceError::MissingDigest)?;
    if name.contains('@') || digest.contains('@') {
        return Err(ImageReferenceError::MissingDigest);
    }
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(ImageReferenceError::InvalidDigest);
    }
    ensure_name(name)
}

/// Return the 64-character lowercase hex digest after validating a pinned image reference.
pub fn sha256_hex(reference: &str) -> Result<&str, ImageReferenceError> {
    ensure_digest_pinned(reference)?;
    let (_, digest) = reference
        .split_once("@sha256:")
        .ok_or(ImageReferenceError::MissingDigest)?;
    Ok(digest)
}

fn ensure_name(name: &str) -> Result<(), ImageReferenceError> {
    let repository = strip_tag(name)?;
    if !repository.contains("//")
        && repository.split('/').enumerate().all(|(index, segment)| {
            is_repository_segment(segment) || (index == 0 && is_registry_segment(segment))
        })
    {
        Ok(())
    } else {
        Err(ImageReferenceError::InvalidName)
    }
}

fn strip_tag(name: &str) -> Result<&str, ImageReferenceError> {
    let last_slash = name.rfind('/');
    let Some(colon) = name
        .rfind(':')
        .filter(|colon| last_slash.is_none_or(|slash| *colon > slash))
    else {
        return Ok(name);
    };
    let (repository, tag) = name.split_at(colon);
    let tag = &tag[1..];
    if is_tag(tag) {
        Ok(repository)
    } else {
        Err(ImageReferenceError::InvalidName)
    }
}

fn is_repository_segment(segment: &str) -> bool {
    is_alphanumeric_edged(segment)
        && segment.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}

fn is_registry_segment(segment: &str) -> bool {
    let Some((host, port)) = segment.rsplit_once(':') else {
        return false;
    };
    is_repository_segment(host)
        && !port.is_empty()
        && port.bytes().all(|byte| byte.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|port| port != 0)
}

fn is_tag(tag: &str) -> bool {
    is_alphanumeric_edged(tag)
        && tag.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}

fn is_alphanumeric_edged(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
}
