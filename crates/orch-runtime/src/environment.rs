use std::collections::BTreeMap;
use std::fmt;

use zeroize::Zeroize;

use crate::RuntimeError;

#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Expose only at the final process/container injection boundary.
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

impl Drop for SecretString {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum EnvironmentValue {
    Plain(String),
    Secret(SecretString),
}

impl EnvironmentValue {
    pub fn expose(&self) -> &str {
        match self {
            Self::Plain(value) => value,
            Self::Secret(value) => value.expose_secret(),
        }
    }

    pub fn is_secret(&self) -> bool {
        matches!(self, Self::Secret(_))
    }
}

impl fmt::Debug for EnvironmentValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Plain(value) => value.fmt(formatter),
            Self::Secret(value) => value.fmt(formatter),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvironmentVariables(BTreeMap<String, EnvironmentValue>);

impl EnvironmentVariables {
    pub fn insert_plain(
        &mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<(), RuntimeError> {
        self.insert(name.into(), EnvironmentValue::Plain(value.into()))
    }

    pub fn insert_secret(
        &mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<(), RuntimeError> {
        self.insert(
            name.into(),
            EnvironmentValue::Secret(SecretString::new(value)),
        )
    }

    fn insert(&mut self, name: String, value: EnvironmentValue) -> Result<(), RuntimeError> {
        ensure_name(&name)?;
        if value.expose().contains('\0') {
            return Err(RuntimeError::invalid(
                "environment",
                "values must not contain a NUL byte",
            ));
        }
        self.0.insert(name, value);
        Ok(())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &EnvironmentValue)> {
        self.0.iter().map(|(name, value)| (name.as_str(), value))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

fn ensure_name(name: &str) -> Result<(), RuntimeError> {
    let mut bytes = name.bytes();
    let is_valid = bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
    if !is_valid || name.len() > 256 {
        return Err(RuntimeError::invalid(
            "environment",
            "names must be portable shell identifiers",
        ));
    }
    Ok(())
}
