use crate::FiremageConfig;
use deployer::DeployError;
use reqwest::{Client, Method, Response, StatusCode, header};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use std::{path::Path, time::Duration};
use tokio::io::AsyncReadExt;
use url::Url;
use uuid::Uuid;

pub(crate) struct Api {
    pub(crate) base: Url,
    pub(crate) http: Client,
}

#[derive(Deserialize)]
struct Principal {
    id: Uuid,
    admin: bool,
}

impl Api {
    pub(crate) async fn connect(config: &FiremageConfig) -> Result<Self, DeployError> {
        config.validate()?;
        let token = read(&config.token_file).await?;
        let token = std::str::from_utf8(&token)
            .map_err(|_| DeployError::Invalid)?
            .trim();
        if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(DeployError::Invalid);
        }
        let mut auth = header::HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| DeployError::Invalid)?;
        auth.set_sensitive(true);
        let mut headers = header::HeaderMap::new();
        headers.insert(header::AUTHORIZATION, auth);
        let mut builder = Client::builder()
            .no_proxy()
            .default_headers(headers)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_mins(18));
        if let Some(path) = &config.ca_file {
            let roots = reqwest::Certificate::from_pem_bundle(&read(path).await?)
                .map_err(|_| DeployError::Invalid)?;
            if roots.is_empty() {
                return Err(DeployError::Invalid);
            }
            for root in roots {
                builder = builder.add_root_certificate(root);
            }
        }
        let api = Self {
            base: config.api.clone(),
            http: builder.build().map_err(|_| DeployError::Invalid)?,
        };
        api.verify_owner(config.owner_id).await?;
        Ok(api)
    }

    pub(crate) async fn verify_owner(&self, owner: Uuid) -> Result<(), DeployError> {
        let me: Principal = self.get("v1/me").await?;
        if me.id != owner || !me.admin {
            return Err(DeployError::Conflict);
        }
        Ok(())
    }

    pub(crate) async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Response, DeployError> {
        let url = self.base.join(path).map_err(|_| DeployError::Invalid)?;
        let mut request = self.http.request(method, url);
        if let Some(value) = body {
            request = request.json(value);
        }
        request.send().await.map_err(|_| DeployError::Unavailable)
    }

    pub(crate) async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, DeployError> {
        Self::decode(self.send(Method::GET, path, None).await?).await
    }

    pub(crate) async fn decode<T: DeserializeOwned>(response: Response) -> Result<T, DeployError> {
        let mut response = Self::success(response)?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| DeployError::Unavailable)?
        {
            if bytes.len() + chunk.len() > 2_097_152 {
                return Err(DeployError::Unavailable);
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| DeployError::Unavailable)
    }

    pub(crate) fn success(response: Response) -> Result<Response, DeployError> {
        if response.status().is_success() {
            Ok(response)
        } else if response.status() == StatusCode::CONFLICT {
            Err(DeployError::Conflict)
        } else {
            Err(DeployError::Unavailable)
        }
    }

    pub(crate) async fn delete(&self, path: &str) -> Result<(), DeployError> {
        let response = self.send(Method::DELETE, path, None).await?;
        if response.status() != StatusCode::NOT_FOUND {
            Self::success(response)?;
        }
        Ok(())
    }
}

async fn read(path: &Path) -> Result<Vec<u8>, DeployError> {
    let mut value = Vec::new();
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|_| DeployError::Unavailable)?;
    file.take(65537)
        .read_to_end(&mut value)
        .await
        .map_err(|_| DeployError::Unavailable)?;
    if value.is_empty() || value.len() > 65536 {
        return Err(DeployError::Invalid);
    }
    Ok(value)
}
