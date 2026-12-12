use crate::{OidcError, ProviderFailure};
use gatehouse_trace_context::{Operation, note_peer, note_status, operation_result};
use openidconnect::{HttpRequest, HttpResponse};
use std::{path::Path, time::Duration};

#[cfg(test)]
type MockHttp = Box<dyn Fn(HttpRequest) -> Result<HttpResponse, OidcError> + Send + Sync>;

const MAX_BODY: usize = 1024 * 1024;

pub(crate) struct HttpClient {
    client: reqwest::Client,
    #[cfg(test)]
    pub(crate) mock: Option<MockHttp>,
}
impl HttpClient {
    pub(crate) fn new(ca_file: Option<&Path>) -> Result<Self, OidcError> {
        let mut builder = reqwest::Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(10));
        if let Some(path) = ca_file {
            for certificate in crate::ca::public_roots(path)? {
                builder = builder.add_root_certificate(certificate);
            }
        }
        let client = builder.build().map_err(|error| {
            // reqwest defers DER validation of added root certificates until build().
            if ca_file.is_some() {
                OidcError::Invalid("OIDC CA file contains an invalid certificate")
            } else {
                OidcError::Unavailable(ProviderFailure::request(error))
            }
        })?;
        Ok(Self {
            client,
            #[cfg(test)]
            mock: None,
        })
    }

    /// One call to the provider: a client span named for what it asks, discovery (and keys),
    /// a token or the user's claims. The span carries no URL, header or body.
    pub(crate) async fn send(&self, request: HttpRequest) -> Result<HttpResponse, OidcError> {
        let operation = if request.method() == openidconnect::http::Method::POST {
            Operation::OidcToken
        } else if request
            .headers()
            .contains_key(openidconnect::http::header::AUTHORIZATION)
        {
            Operation::OidcUserInfo
        } else {
            Operation::OidcDiscovery
        };
        operation_result(operation, self.send_traced(request)).await
    }

    async fn send_traced(&self, request: HttpRequest) -> Result<HttpResponse, OidcError> {
        ensure_https(&request.uri().to_string(), true, "request URL")?;
        if let Some(host) = request.uri().authority() {
            note_peer(host.as_str(), Some(request.uri().path()));
        }
        if request.body().len() > 16_384 {
            return Err(OidcError::Invalid("request body exceeds the limit"));
        }
        #[cfg(test)]
        if let Some(mock) = &self.mock {
            let response = mock(request)?;
            return if response.status().is_redirection() {
                Err(OidcError::Unavailable(ProviderFailure::Redirect))
            } else if response.body().len() > MAX_BODY {
                Err(OidcError::Unavailable(ProviderFailure::TooLarge))
            } else {
                Ok(response)
            };
        }
        let (parts, body) = request.into_parts();
        let mut response = self
            .client
            .request(parts.method, parts.uri.to_string())
            .headers(parts.headers)
            .body(body)
            .send()
            .await
            .map_err(request_failed)?;
        note_status(response.status().as_u16());
        if response.status().is_redirection() {
            return Err(OidcError::Unavailable(ProviderFailure::Redirect));
        }
        let too_large = || OidcError::Unavailable(ProviderFailure::TooLarge);
        if response
            .content_length()
            .is_some_and(|length| length > MAX_BODY as u64)
        {
            return Err(too_large());
        }
        let mut builder = openidconnect::http::Response::builder().status(response.status());
        if let Some(headers) = builder.headers_mut() {
            *headers = response.headers().clone();
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(request_failed)? {
            if chunk.len() > MAX_BODY - body.len() {
                return Err(too_large());
            }
            body.extend_from_slice(&chunk);
        }
        builder
            .body(body)
            .map_err(|_| OidcError::Invalid("provider response headers"))
    }
}

fn request_failed(error: reqwest::Error) -> OidcError {
    OidcError::Unavailable(ProviderFailure::request(error))
}

/// `what` names the URL in the error; the value itself may hold credentials and is not kept.
pub(crate) fn ensure_https(
    value: &str,
    allow_query: bool,
    what: &'static str,
) -> Result<url::Url, OidcError> {
    let url = url::Url::parse(value).map_err(|_| OidcError::Invalid(what))?;
    if value.len() > 4096
        || url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || (!allow_query && url.query().is_some())
    {
        return Err(OidcError::Invalid(what));
    }
    Ok(url)
}

impl<'a> openidconnect::AsyncHttpClient<'a> for HttpClient {
    type Error = OidcError;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<HttpResponse, OidcError>> + Send + 'a>,
    >;
    fn call(&'a self, request: HttpRequest) -> Self::Future {
        Box::pin(self.send(request))
    }
}
