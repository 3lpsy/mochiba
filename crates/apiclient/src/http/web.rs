use gloo_net::http::{Method as HttpMethod, Request, RequestBuilder, Response};
use wasm_bindgen::JsCast;
use web_sys::{
    ReadableStreamDefaultReader, ReadableStreamReadResult, RequestCache, RequestCredentials,
    RequestRedirect,
};

use super::url::{CSRF_HEADER, base, join};
use crate::{
    ApiBytesResponse, ApiClientError, ApiRequest, ApiResponse, BoundedBody, Method, RESPONSE_LIMIT,
    Transport,
};

/// Same-origin or explicit-origin browser HTTP transport backed by `fetch`.
#[derive(Clone, Debug)]
pub struct HttpTransport {
    base: String,
}

impl HttpTransport {
    /// Targets an explicit origin; returns `Result` to match the native constructor.
    pub fn new(base_url: &str) -> Result<Self, ApiClientError> {
        Ok(Self {
            base: base(base_url),
        })
    }

    /// Calls the page's own origin with `SameOrigin` credentials and no redirects.
    pub const fn same_origin() -> Self {
        Self {
            base: String::new(),
        }
    }

    fn build_request(&self, request: ApiRequest, accept: &str) -> Result<Request, ApiClientError> {
        let method = match request.method {
            Method::Get => HttpMethod::GET,
            Method::Post => HttpMethod::POST,
            Method::Put => HttpMethod::PUT,
            Method::Patch => HttpMethod::PATCH,
            Method::Delete => HttpMethod::DELETE,
        };
        let target = join(&self.base, &request);
        let mut builder = RequestBuilder::new(&target)
            .method(method)
            .credentials(RequestCredentials::SameOrigin)
            .redirect(RequestRedirect::Error)
            .cache(RequestCache::NoStore)
            .header("Accept", accept);
        if let Some(csrf) = &request.csrf_token {
            builder = builder.header(CSRF_HEADER, csrf);
        }
        match request.body {
            Some(body) => builder
                .header("Content-Type", "application/json")
                .body(body),
            None => builder.build(),
        }
        .map_err(|_| ApiClientError::Request("failed to build browser HTTP request"))
    }
}

impl Transport for HttpTransport {
    async fn send(&self, request: ApiRequest) -> Result<ApiResponse, ApiClientError> {
        let built = self.build_request(request, "application/json")?;
        let response = built
            .send()
            .await
            .map_err(|error| ApiClientError::Transport(error.to_string()))?;
        let status = response.status();
        if !(200..=299).contains(&status) {
            let body = read_body(&response).await.unwrap_or_default();
            return Ok(ApiResponse { status, body });
        }
        ensure_content_length(&response)?;
        let body = read_body(&response).await?;
        Ok(ApiResponse { status, body })
    }

    async fn send_bytes(&self, request: ApiRequest) -> Result<ApiBytesResponse, ApiClientError> {
        let built = self.build_request(request, "audio/*")?;
        let response = built
            .send()
            .await
            .map_err(|error| ApiClientError::Transport(error.to_string()))?;
        let status = response.status();
        let content_type = response.headers().get("content-type");
        if !(200..=299).contains(&status) {
            let body = read_bounded(&response)
                .await
                .map(BoundedBody::into_bytes)
                .unwrap_or_default();
            return Ok(ApiBytesResponse {
                status,
                content_type,
                body,
            });
        }
        ensure_content_length(&response)?;
        let body = read_bounded(&response).await?.into_bytes();
        Ok(ApiBytesResponse {
            status,
            content_type,
            body,
        })
    }
}

fn ensure_content_length(response: &Response) -> Result<(), ApiClientError> {
    if response
        .headers()
        .get("content-length")
        .and_then(|value| value.parse::<u64>().ok())
        .is_some_and(|size| size > RESPONSE_LIMIT as u64)
    {
        return Err(ApiClientError::Decode(
            "response content-length exceeded size limit".to_owned(),
        ));
    }
    Ok(())
}

async fn read_body(response: &Response) -> Result<String, ApiClientError> {
    read_bounded(response).await?.finish()
}

// Chunked reads stop at RESPONSE_LIMIT so an answer without Content-Length cannot fill tab memory.
async fn read_bounded(response: &Response) -> Result<BoundedBody, ApiClientError> {
    let mut body = BoundedBody::default();
    let Some(stream) = response.body() else {
        return Ok(body);
    };
    let reader: ReadableStreamDefaultReader = stream.get_reader().unchecked_into();
    loop {
        let chunk: ReadableStreamReadResult = wasm_bindgen_futures::JsFuture::from(reader.read())
            .await
            .map_err(|error| ApiClientError::Transport(format!("{error:?}")))?
            .unchecked_into();
        if chunk.get_done().unwrap_or(true) {
            return Ok(body);
        }
        let value: js_sys::Uint8Array = chunk
            .get_value()
            .dyn_into()
            .map_err(|_| ApiClientError::Decode("non-binary response stream chunk".to_owned()))?;
        let pushed = usize::try_from(value.length())
            .map_err(|_| ApiClientError::Decode("chunk length overflow".to_owned()))
            .and_then(|len| body.push(len, |target| value.copy_to(target)));
        if let Err(error) = pushed {
            let _ = reader.cancel();
            return Err(error);
        }
    }
}
