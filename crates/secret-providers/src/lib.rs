//! Resolve operator-configured, read-only secret references on demand.
mod command;
mod source;

pub use source::{ProviderKind, Source};
use std::collections::BTreeMap;
use std::path::Path;
use zeroize::Zeroizing;

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("invalid secret provider configuration")]
    Invalid,
    #[error("secret provider unavailable")]
    Unavailable,
}

#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretProviders {
    #[serde(default)]
    sources: BTreeMap<String, Source>,
}

impl SecretProviders {
    pub fn load(file: &Path) -> Result<Self, ProviderError> {
        let text = std::fs::read_to_string(file).map_err(|_| ProviderError::Invalid)?;
        let config: Self = toml::from_str(&text).map_err(|_| ProviderError::Invalid)?;
        for (alias, source) in &config.sources {
            if alias.is_empty()
                || alias.len() > 128
                || !alias
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            {
                return Err(ProviderError::Invalid);
            }
            source.validate()?;
        }
        Ok(config)
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, ProviderKind)> {
        self.sources
            .iter()
            .map(|(alias, src)| (alias.as_str(), src.kind()))
    }

    pub fn contains(&self, alias: &str) -> bool {
        self.sources.contains_key(alias)
    }

    pub async fn resolve(&self, alias: &str) -> Result<Zeroizing<String>, ProviderError> {
        let src = self.sources.get(alias).ok_or(ProviderError::Unavailable)?;
        command::resolve(src).await
    }
}

#[cfg(test)]
mod tests;
