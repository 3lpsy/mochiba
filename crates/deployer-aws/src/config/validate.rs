use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path},
};

use deployer::DeployError;
use url::Url;

use crate::config::{
    AwsEc2DeployConfig, MAX_ALLOWED_INSTANCE_TYPES, MAX_EXTRA_TAGS, MAX_HOURLY_GUARD,
    MAX_LIFETIME_SECONDS, MAX_ROOT_VOLUME_GIB, MAX_SECURITY_GROUPS, MAX_TAG_KEY_BYTES,
    MAX_TAG_VALUE_BYTES, MIN_LIFETIME_SECONDS, MIN_ROOT_VOLUME_GIB,
};

const MAX_PATH_BYTES: usize = 4_096;
const IAM_PARTITIONS: &[&str] = &[
    "arn:aws:",
    "arn:aws-cn:",
    "arn:aws-us-gov:",
    "arn:aws-iso:",
    "arn:aws-iso-b:",
];

impl AwsEc2DeployConfig {
    /// Validates all EC2 deployment parameters and billing guardrails at the boundary.
    pub fn validate(&self) -> Result<(), DeployError> {
        let endpoint = self.effective_endpoint()?;
        let is_valid = is_valid_region(&self.region)
            && is_valid_owner_id(&self.owner_id)
            && self.endpoint.as_ref().is_none_or(is_valid_endpoint)
            && is_valid_endpoint(&endpoint)
            && is_clean_absolute_path(&self.credentials_file)
            && self.ca_file.as_deref().is_none_or(is_clean_absolute_path)
            && is_valid_ec2_id(&self.ami_id, "ami-")
            && is_valid_ec2_id(&self.subnet_id, "subnet-")
            && self
                .iam_instance_profile
                .as_deref()
                .is_none_or(is_valid_instance_profile)
            && self.key_name.as_deref().is_none_or(is_valid_key_name)
            && (MIN_ROOT_VOLUME_GIB..=MAX_ROOT_VOLUME_GIB).contains(&self.root_volume_gib)
            && self
                .root_device_name
                .as_deref()
                .is_none_or(is_valid_device_name)
            && self
                .max_hourly_guard
                .is_none_or(|limit| (1..=MAX_HOURLY_GUARD).contains(&limit))
            && self
                .max_lifetime_seconds
                .is_none_or(|ttl| (MIN_LIFETIME_SECONDS..=MAX_LIFETIME_SECONDS).contains(&ttl));
        if !is_valid {
            return Err(DeployError::Invalid);
        }
        validate_instance_types(&self.instance_type, &self.allowed_instance_types)?;
        validate_security_groups(&self.security_group_ids)?;
        validate_extra_tags(&self.extra_tags)
    }
}

fn validate_instance_types(instance_type: &str, allowed: &[String]) -> Result<(), DeployError> {
    if !is_valid_instance_type(instance_type)
        || allowed.is_empty()
        || allowed.len() > MAX_ALLOWED_INSTANCE_TYPES
        || allowed.iter().any(|item| !is_valid_instance_type(item))
        || !allowed.iter().any(|item| item == instance_type)
    {
        return Err(DeployError::Invalid);
    }
    Ok(())
}

fn validate_security_groups(groups: &[String]) -> Result<(), DeployError> {
    if groups.is_empty() || groups.len() > MAX_SECURITY_GROUPS {
        return Err(DeployError::Invalid);
    }
    let mut seen = BTreeSet::new();
    for group in groups {
        if !is_valid_ec2_id(group, "sg-") || !seen.insert(group.as_str()) {
            return Err(DeployError::Invalid);
        }
    }
    Ok(())
}

fn validate_extra_tags(tags: &BTreeMap<String, String>) -> Result<(), DeployError> {
    if tags.len() > MAX_EXTRA_TAGS {
        return Err(DeployError::Invalid);
    }
    for (key, value) in tags {
        if key.is_empty()
            || key.len() > MAX_TAG_KEY_BYTES
            || key.trim() != key
            || value.len() > MAX_TAG_VALUE_BYTES
            || is_control_char_present(key)
            || is_control_char_present(value)
        {
            return Err(DeployError::Invalid);
        }
        let lower = key.to_ascii_lowercase();
        if lower == "name" || lower.starts_with("mochiba:") || lower.starts_with("aws:") {
            return Err(DeployError::Invalid);
        }
    }
    Ok(())
}

fn is_valid_region(region: &str) -> bool {
    if !(5..=32).contains(&region.len()) {
        return false;
    }
    let parts: Vec<&str> = region.split('-').collect();
    if !(3..=4).contains(&parts.len()) {
        return false;
    }
    let is_first_ok =
        (2..=4).contains(&parts[0].len()) && parts[0].bytes().all(|b| b.is_ascii_lowercase());
    let last = parts[parts.len() - 1];
    let is_last_ok = (1..=2).contains(&last.len()) && last.bytes().all(|b| b.is_ascii_digit());
    let are_mid_ok = parts[1..parts.len() - 1].iter().all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    });
    is_first_ok && is_last_ok && are_mid_ok
}

fn is_valid_endpoint(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str().is_some()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none()
}

fn is_clean_absolute_path(path: &Path) -> bool {
    let Some(raw) = path.to_str() else {
        return false;
    };
    path.is_absolute()
        && raw.len() > 1
        && raw.len() <= MAX_PATH_BYTES
        && !is_control_char_present(raw)
        && path
            .components()
            .all(|c| !matches!(c, Component::ParentDir | Component::CurDir))
}

pub(crate) fn is_valid_ec2_id(value: &str, prefix: &str) -> bool {
    let Some(suffix) = value.strip_prefix(prefix) else {
        return false;
    };
    matches!(suffix.len(), 8 | 17)
        && suffix
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_valid_owner_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_valid_instance_type(value: &str) -> bool {
    let Some((family, size)) = value.split_once('.') else {
        return false;
    };
    if !(3..=32).contains(&value.len())
        || family.is_empty()
        || size.is_empty()
        || size.contains('.')
    {
        return false;
    }
    let is_token = |s: &str, must_start_alpha: bool| {
        let b = s.as_bytes();
        let first_ok = if must_start_alpha {
            b[0].is_ascii_lowercase()
        } else {
            b[0].is_ascii_alphanumeric()
        };
        first_ok
            && b[b.len() - 1].is_ascii_alphanumeric()
            && b.iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
    };
    is_token(family, true) && is_token(size, false)
}

fn is_valid_instance_profile(value: &str) -> bool {
    if value.is_empty() || value.len() > 256 || is_control_char_present(value) {
        return false;
    }
    let is_iam_char = |b: u8| {
        b.is_ascii_alphanumeric() || matches!(b, b'+' | b'=' | b',' | b'.' | b'@' | b'_' | b'-')
    };
    if value.starts_with("arn:") {
        IAM_PARTITIONS.iter().any(|p| value.starts_with(p))
            && value.contains(":iam::")
            && value.contains(":instance-profile/")
            && value
                .bytes()
                .all(|b| is_iam_char(b) || matches!(b, b':' | b'/'))
    } else {
        value.len() <= 128 && value.bytes().all(is_iam_char)
    }
}

fn is_valid_key_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 255
        && value.trim() == value
        && !is_control_char_present(value)
        && value.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

fn is_valid_device_name(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("/dev/") else {
        return false;
    };
    !rest.is_empty()
        && value.len() <= 32
        && !rest.ends_with('/')
        && !rest.contains("..")
        && !rest.contains("//")
        && rest
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'/'))
}

fn is_control_char_present(value: &str) -> bool {
    value
        .chars()
        .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
}
