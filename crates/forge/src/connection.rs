use crate::{Connection, ForgeKind};
use gatehouse_trace_context::{Operation, note_host, note_status, operation_result};
use reqwest::{Method, StatusCode};
use serde_json::Value;
use std::time::Duration;

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("invalid repository connection")]
    Configuration,
    #[error("repository item is unavailable")]
    NotFound,
    #[error("repository action is outside the grant")]
    Denied,
    #[error("repository operation unavailable")]
    Unavailable,
    #[error("pull request changed or the host rejected the operation")]
    Conflict,
    #[error("host returned an invalid response")]
    Response,
}

static CLIENT: std::sync::OnceLock<Option<reqwest::Client>> = std::sync::OnceLock::new();

impl Connection {
    pub(super) fn collection(&self) -> Result<&'static str, Error> {
        match self.kind {
            ForgeKind::Azure | ForgeKind::Bitbucket => Ok("pullrequests"),
            ForgeKind::Gitlab => Ok("merge_requests"),
            ForgeKind::Github | ForgeKind::Forgejo => Ok("pulls"),
            ForgeKind::Git => Err(Error::Denied),
        }
    }

    pub(super) async fn call(
        &self,
        method: Method,
        path: &str,
        params: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<Value, Error> {
        let bytes = self.fetch(method, path, params, body).await?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|_| Error::Response)
    }
    pub(super) async fn fetch(
        &self,
        method: Method,
        path: &str,
        params: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<Vec<u8>, Error> {
        operation_result(
            Operation::ForgeCall,
            self.fetch_traced(method, path, params, body),
        )
        .await
    }

    async fn fetch_traced(
        &self,
        method: Method,
        path: &str,
        params: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<Vec<u8>, Error> {
        let base = self.api.as_ref().ok_or(Error::Configuration)?;
        let mut url = base.clone();
        url.set_path(&format!("{}/{}", base.path().trim_end_matches('/'), path));
        url.query_pairs_mut()
            .extend_pairs(params.iter().map(|(k, v)| (*k, v.as_str())));
        if self.kind == ForgeKind::Azure {
            url.query_pairs_mut().append_pair("api-version", "7.1");
        }
        let owned_client;
        let client = if let Some(policy) = &self.outbound_policy {
            owned_client = crate::ssrf::build_pinned_client(policy, &url).await?;
            &owned_client
        } else {
            CLIENT
                .get_or_init(|| {
                    reqwest::Client::builder()
                        .timeout(Duration::from_secs(15))
                        .redirect(reqwest::redirect::Policy::none())
                        .user_agent("mochiba")
                        .build()
                        .ok()
                })
                .as_ref()
                .ok_or(Error::Unavailable)?
        };
        let token = self.api_token()?;
        // The host only: a forge path names private repositories.
        note_host(&url);
        let request = client.request(method, url);
        let mut request = match self.kind {
            ForgeKind::Gitlab => request.header("PRIVATE-TOKEN", token.as_str()),
            ForgeKind::Forgejo => {
                request.header("Authorization", format!("token {}", token.as_str()))
            }
            ForgeKind::Azure => request.basic_auth("", Some(token.as_str())),
            ForgeKind::Bitbucket if self.api_username.is_some() => request.basic_auth(
                self.api_username.as_deref().unwrap_or_default(),
                Some(token.as_str()),
            ),
            ForgeKind::Bitbucket | ForgeKind::Github => request.bearer_auth(token.as_str()),
            ForgeKind::Git => return Err(Error::Denied),
        };
        if let Some(body) = body {
            request = request.json(&body);
        }
        let mut response = request.send().await.map_err(|_| Error::Unavailable)?;
        note_status(response.status().as_u16());
        if !response.status().is_success() {
            return Err(match response.status() {
                StatusCode::NOT_FOUND => Error::NotFound,
                StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED => Error::Denied,
                StatusCode::CONFLICT
                | StatusCode::UNPROCESSABLE_ENTITY
                | StatusCode::METHOD_NOT_ALLOWED => Error::Conflict,
                _ => Error::Unavailable,
            });
        }
        let mut bytes = Vec::new();
        while let Some(part) = response.chunk().await.map_err(|_| Error::Unavailable)? {
            if bytes.len() + part.len() > 2 * 1024 * 1024 {
                return Err(Error::Response);
            }
            bytes.extend_from_slice(&part);
        }
        Ok(bytes)
    }
}
