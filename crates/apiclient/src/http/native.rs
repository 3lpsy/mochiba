use super::url::{CSRF_HEADER, base, join};
use crate::{
    ApiBytesResponse, ApiClientError, ApiRequest, ApiResponse, BoundedBody, Method, RESPONSE_LIMIT,
    Transport,
};

/// Native HTTP transport backed by `reqwest`, matching the browser's no-redirect and body-cap rules.
#[derive(Clone, Debug)]
pub struct HttpTransport {
    base: String,
    client: reqwest::Client,
}

impl HttpTransport {
    /// Targets `base_url` without following redirects.
    pub fn new(base_url: &str) -> Result<Self, ApiClientError> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| ApiClientError::Transport(error.to_string()))?;
        Ok(Self {
            base: base(base_url),
            client,
        })
    }

    fn build_request(&self, request: ApiRequest, accept: &str) -> reqwest::RequestBuilder {
        let method = match request.method {
            Method::Get => reqwest::Method::GET,
            Method::Post => reqwest::Method::POST,
            Method::Put => reqwest::Method::PUT,
            Method::Patch => reqwest::Method::PATCH,
            Method::Delete => reqwest::Method::DELETE,
        };
        let target = join(&self.base, &request);
        let mut builder = self.client.request(method, target).header("Accept", accept);
        if let Some(csrf) = &request.csrf_token {
            builder = builder.header(CSRF_HEADER, csrf);
        }
        if let Some(body) = request.body {
            builder = builder
                .header("Content-Type", "application/json")
                .body(body);
        }
        builder
    }
}

impl Transport for HttpTransport {
    async fn send(&self, request: ApiRequest) -> Result<ApiResponse, ApiClientError> {
        let mut response = self
            .build_request(request, "application/json")
            .send()
            .await
            .map_err(|error| ApiClientError::Transport(error.to_string()))?;
        let status = response.status().as_u16();
        let bounded = read_bounded(&mut response, status).await?;
        let Some(bounded) = bounded else {
            return Ok(ApiResponse {
                status,
                body: String::new(),
            });
        };
        let body = if (200..=299).contains(&status) {
            bounded.finish()?
        } else {
            bounded.finish().unwrap_or_default()
        };
        Ok(ApiResponse { status, body })
    }

    async fn send_bytes(&self, request: ApiRequest) -> Result<ApiBytesResponse, ApiClientError> {
        let mut response = self
            .build_request(request, "audio/*")
            .send()
            .await
            .map_err(|error| ApiClientError::Transport(error.to_string()))?;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let Some(bounded) = read_bounded(&mut response, status).await? else {
            return Ok(ApiBytesResponse {
                status,
                content_type,
                body: Vec::new(),
            });
        };
        Ok(ApiBytesResponse {
            status,
            content_type,
            body: bounded.into_bytes(),
        })
    }
}

async fn read_bounded(
    response: &mut reqwest::Response,
    status: u16,
) -> Result<Option<BoundedBody>, ApiClientError> {
    if (200..=299).contains(&status)
        && response
            .content_length()
            .is_some_and(|size| size > RESPONSE_LIMIT as u64)
    {
        return Err(ApiClientError::Decode(
            "response content-length exceeded size limit".to_owned(),
        ));
    }
    let mut bounded = BoundedBody::default();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| ApiClientError::Transport(error.to_string()))?
    {
        let pushed = bounded.push(chunk.len(), |target| target.copy_from_slice(&chunk));
        if let Err(error) = pushed {
            if (200..=299).contains(&status) {
                return Err(error);
            }
            return Ok(None);
        }
    }
    Ok(Some(bounded))
}
