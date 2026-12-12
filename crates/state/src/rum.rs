use serde::Serialize;

use crate::{Gatehouse, ServerError};

#[derive(Clone, Serialize)]
pub struct RumConfig {
    organization: String,
    client_token: String,
    site: String,
    service: String,
    env: String,
    version: &'static str,
    session_sample_rate: u32,
    tracing_enabled: bool,
    source_revision: Option<&'static str>,
}

impl RumConfig {
    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, ServerError> {
        match get("GATEHOUSE_RUM_ENABLED").as_deref() {
            None | Some("" | "false" | "0") => return Ok(None),
            Some("true" | "1") => {}
            _ => return Err(ServerError::Invalid),
        }
        let config = Self {
            organization: get("GATEHOUSE_RUM_ORGANIZATION").unwrap_or_default(),
            client_token: get("GATEHOUSE_RUM_CLIENT_TOKEN").unwrap_or_default(),
            site: get("GATEHOUSE_RUM_SITE").unwrap_or_default(),
            service: get("GATEHOUSE_RUM_SERVICE").unwrap_or_else(|| "gatehouse-webui".into()),
            env: get("GATEHOUSE_RUM_ENVIRONMENT").unwrap_or_else(|| "production".into()),
            version: env!("CARGO_PKG_VERSION"),
            session_sample_rate: get("GATEHOUSE_RUM_SESSION_SAMPLE_RATE")
                .map_or(Ok(100), |v| v.parse())
                .map_err(|_| ServerError::Invalid)?,
            tracing_enabled: matches!(
                get("GATEHOUSE_TRACING_ENABLED").as_deref(),
                Some("true" | "1")
            ),
            source_revision: option_env!("GATEHOUSE_SOURCE_REVISION")
                .or(option_env!("FORGE_CI_SOURCE_REVISION"))
                .filter(|v| {
                    v.len() == 40
                        && v.bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                }),
        };
        if !is_token(&config.organization, 64)
            || !is_token(&config.client_token, 128)
            || !is_name(&config.service)
            || !is_name(&config.env)
            || (!config.site.is_empty() && !is_site(&config.site))
            || config.session_sample_rate > 100
        {
            return Err(ServerError::Invalid);
        }
        Ok(Some(config))
    }
}

impl Gatehouse {
    pub fn with_rum_env(mut self) -> Result<Self, ServerError> {
        self.rum = RumConfig::from_lookup(|key| std::env::var(key).ok())?;
        Ok(self)
    }
}

fn is_token(value: &str, max: usize) -> bool {
    (1..=max).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
fn is_name(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}
fn is_site(value: &str) -> bool {
    let (host, port) = value
        .split_once(':')
        .map_or((value, None), |(host, port)| (host, Some(port)));
    value.len() <= 255
        && port.is_none_or(|p| {
            !p.is_empty()
                && p.len() <= 5
                && p.bytes().all(|b| b.is_ascii_digit())
                && p.parse::<u16>().is_ok_and(|p| p > 0)
        })
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

#[cfg(test)]
#[path = "rum/tests.rs"]
mod tests;
