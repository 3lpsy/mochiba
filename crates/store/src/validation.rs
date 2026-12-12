use std::collections::BTreeSet;

use crate::{Change, StoreError};

pub const MAX_DOCUMENT_BYTES: usize = 1_048_576;
pub const MAX_BATCH_BYTES: usize = 8 * MAX_DOCUMENT_BYTES;
pub const MAX_CHANGES: usize = 100;
pub const MAX_LIST_LIMIT: u64 = 1000;

pub(crate) fn ensure_kind(kind: &str) -> Result<(), StoreError> {
    if kind.is_empty()
        || kind.len() > 64
        || !kind.as_bytes()[0].is_ascii_lowercase()
        || !kind.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
    {
        return Err(StoreError::Invalid(
            "kind must be a lowercase identifier of at most 64 bytes",
        ));
    }
    Ok(())
}

/// The rule for a client-chosen record id: every such id is also a valid key.
#[must_use]
pub fn is_record_name(id: &str) -> bool {
    is_key(id, b"_-")
}

fn is_key(id: &str, punctuation: &[u8]) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || punctuation.contains(&byte))
}

pub(crate) fn ensure_key(kind: &str, id: &str) -> Result<(), StoreError> {
    ensure_kind(kind)?;
    if !is_key(id, b"_-.:") {
        return Err(StoreError::Invalid(
            "ID must contain at most 128 identifier bytes",
        ));
    }
    Ok(())
}

pub(crate) fn ensure_changes(changes: &[Change]) -> Result<(), StoreError> {
    if changes.is_empty() || changes.len() > MAX_CHANGES {
        return Err(StoreError::Invalid("batch must contain 1 to 100 changes"));
    }
    let mut keys = BTreeSet::new();
    let mut total = 0;
    for change in changes {
        ensure_key(&change.kind, &change.id)?;
        if !keys.insert((&change.kind, &change.id)) {
            return Err(StoreError::Invalid("batch repeats a document key"));
        }
        if let Some(revision) = change.expected_revision {
            if revision == 0 || revision >= i64::MAX as u64 {
                return Err(StoreError::Invalid(
                    "expected revision is outside the supported range",
                ));
            }
        } else if change.value.is_none() {
            return Err(StoreError::Invalid(
                "deletion requires an expected revision",
            ));
        }
        if let Some(value) = &change.value {
            total += ensure_value(value)?;
            if total > MAX_BATCH_BYTES {
                return Err(StoreError::Invalid("batch exceeds the size limit"));
            }
        }
    }
    if total > MAX_BATCH_BYTES {
        return Err(StoreError::Invalid("batch exceeds the size limit"));
    }
    Ok(())
}

pub(crate) fn ensure_value(value: &serde_json::Value) -> Result<usize, StoreError> {
    let mut budget = MAX_DOCUMENT_BYTES;
    ensure_depth(value, 0, &mut budget)?;
    let mut writer = LimitedWriter { count: 0 };
    serde_json::to_writer(&mut writer, value)
        .map_err(|_| StoreError::Invalid("document exceeds the size limit"))?;
    Ok(writer.count)
}

fn ensure_depth(
    value: &serde_json::Value,
    depth: usize,
    budget: &mut usize,
) -> Result<(), StoreError> {
    if *budget == 0 {
        return Err(StoreError::Invalid("document complexity exceeds the limit"));
    }
    *budget -= 1;
    if depth > 64 {
        return Err(StoreError::Invalid("document nesting exceeds the limit"));
    }
    match value {
        serde_json::Value::Array(values) => {
            for value in values {
                ensure_depth(value, depth + 1, budget)?;
            }
        }
        serde_json::Value::Object(values) => {
            for value in values.values() {
                ensure_depth(value, depth + 1, budget)?;
            }
        }
        _ => {}
    }
    Ok(())
}

struct LimitedWriter {
    count: usize,
}
impl std::io::Write for LimitedWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > MAX_DOCUMENT_BYTES - self.count {
            return Err(std::io::Error::other("document limit"));
        }
        self.count += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
