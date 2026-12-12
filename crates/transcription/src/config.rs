use crate::{Transcriber, TranscriptionError};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use std::{io::Read, path::Path, time::Duration};
use url::Url;

impl Transcriber {
    pub fn from_env() -> Result<Option<Self>, TranscriptionError> {
        let endpoint = std::env::var_os("MOCHIBA_TRANSCRIPTION_URL");
        let model = std::env::var_os("MOCHIBA_TRANSCRIPTION_MODEL");
        let token = std::env::var_os("MOCHIBA_TRANSCRIPTION_TOKEN_FILE");
        if endpoint.is_none() && model.is_none() && token.is_none() {
            return Ok(None);
        }
        Self::new(
            endpoint
                .as_deref()
                .and_then(|v| v.to_str())
                .ok_or(TranscriptionError::Configuration)?,
            model
                .as_deref()
                .and_then(|v| v.to_str())
                .ok_or(TranscriptionError::Configuration)?,
            token.as_deref().map(Path::new),
        )
        .map(Some)
    }

    pub fn new(
        endpoint: &str,
        model: &str,
        token_file: Option<&Path>,
    ) -> Result<Self, TranscriptionError> {
        let invalid = || TranscriptionError::Configuration;
        let endpoint = Url::parse(endpoint).map_err(|_| invalid())?;
        if endpoint.scheme() != "https"
            || !endpoint.has_host()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || model.is_empty()
            || model.len() > 128
            || !model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))
        {
            return Err(invalid());
        }
        let mut headers = HeaderMap::new();
        if let Some(path) = token_file {
            if !path.is_absolute() {
                return Err(invalid());
            }
            let mut data = String::new();
            std::fs::File::open(path)
                .map_err(|_| invalid())?
                .take(4097)
                .read_to_string(&mut data)
                .map_err(|_| invalid())?;
            let token = data.trim_end_matches(['\r', '\n']);
            if data.len() > 4096
                || token.is_empty()
                || !token.bytes().all(|byte| byte.is_ascii_graphic())
            {
                return Err(invalid());
            }
            let mut value =
                HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| invalid())?;
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(45))
            .default_headers(headers)
            .build()
            .map_err(|_| invalid())?;
        Ok(Self {
            http,
            endpoint,
            model: model.to_owned(),
        })
    }
}
