use crate::ProviderError;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use url::Url;
use uuid::Uuid;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Vault,
    OnePassword,
    Bitwarden,
}

#[derive(Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case", deny_unknown_fields)]
pub enum Source {
    Vault {
        executable: PathBuf,
        token_file: PathBuf,
        address: Url,
        mount: String,
        path: String,
        field: String,
    },
    OnePassword {
        executable: PathBuf,
        token_file: PathBuf,
        reference: String,
    },
    Bitwarden {
        executable: PathBuf,
        token_file: PathBuf,
        server: Url,
        secret_id: Uuid,
    },
}

impl Source {
    pub(crate) fn kind(&self) -> ProviderKind {
        match self {
            Self::Vault { .. } => ProviderKind::Vault,
            Self::OnePassword { .. } => ProviderKind::OnePassword,
            Self::Bitwarden { .. } => ProviderKind::Bitwarden,
        }
    }

    pub(crate) fn files(&self) -> (&std::path::Path, &std::path::Path) {
        match self {
            Self::Vault {
                executable,
                token_file,
                ..
            }
            | Self::OnePassword {
                executable,
                token_file,
                ..
            }
            | Self::Bitwarden {
                executable,
                token_file,
                ..
            } => (executable, token_file),
        }
    }

    pub(crate) fn validate(&self) -> Result<(), ProviderError> {
        let (executable, token_file) = self.files();
        let valid = match self {
            Self::Vault {
                address,
                mount,
                path,
                field,
                ..
            } => {
                is_https(address)
                    && simple_path(mount)
                    && simple_path(path)
                    && simple_path(field)
                    && !field.contains('/')
            }
            Self::OnePassword { reference, .. } => {
                reference.strip_prefix("op://").is_some_and(|r| {
                    (3..=4).contains(&r.split('/').count())
                        && r.split('/').all(|s| !s.is_empty() && s != ".." && s != ".")
                        && !r.contains(['?', '#'])
                        && !r.chars().any(char::is_control)
                        && r.len() <= 1024
                })
            }
            Self::Bitwarden {
                server, secret_id, ..
            } => is_https(server) && !secret_id.is_nil(),
        };
        if valid && executable.is_absolute() && token_file.is_absolute() {
            Ok(())
        } else {
            Err(ProviderError::Invalid)
        }
    }
}

fn simple_path(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 1024
        && value.split('/').all(|s| {
            !s.is_empty()
                && !s.starts_with('-')
                && s != "."
                && s != ".."
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
}

fn is_https(url: &Url) -> bool {
    url.scheme() == "https"
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}
