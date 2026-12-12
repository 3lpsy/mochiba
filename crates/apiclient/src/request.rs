use std::fmt;

use crate::ApiClientError;

/// Maximum length of a same-origin `/api/v1/` path plus query.
pub const MAX_PATH_LEN: usize = 8192;

/// Maximum serialized JSON request body size (2 MiB).
pub const MAX_REQUEST_BODY_LEN: usize = 2 * 1024 * 1024;

const MAX_CSRF_LEN: usize = 256;

/// HTTP methods used by Gatehouse `/api/v1` endpoints.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl Method {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }

    /// Parses an uppercase HTTP method token into a [`Method`].
    pub fn parse(method: &str) -> Result<Self, ApiClientError> {
        match method {
            "GET" => Ok(Self::Get),
            "POST" => Ok(Self::Post),
            "PUT" => Ok(Self::Put),
            "PATCH" => Ok(Self::Patch),
            "DELETE" => Ok(Self::Delete),
            _ => Err(ApiClientError::Request("unsupported HTTP method")),
        }
    }
}

impl fmt::Display for Method {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// One outbound API request carried by a [`crate::Transport`].
#[derive(Clone, Eq, PartialEq)]
pub struct ApiRequest {
    pub method: Method,
    pub path: String,
    pub query: Option<String>,
    pub body: Option<String>,
    pub csrf_token: Option<String>,
}

// Keep CSRF tokens out of formatted logs and assertion dumps.
impl fmt::Debug for ApiRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ApiRequest")
            .field("method", &self.method)
            .field("path", &self.path)
            .field("query", &self.query)
            .field("has_body", &self.body.is_some())
            .field("has_csrf_token", &self.csrf_token.is_some())
            .finish()
    }
}

impl ApiRequest {
    /// Constructs a request from `method` and a `path` that may include `?query`.
    pub fn new(method: Method, path: impl Into<String>) -> Self {
        let raw = path.into();
        match raw.split_once('?') {
            Some((base, query)) if !query.is_empty() => Self {
                method,
                path: base.to_owned(),
                query: Some(query.to_owned()),
                body: None,
                csrf_token: None,
            },
            Some((base, _)) => Self {
                method,
                path: base.to_owned(),
                query: None,
                body: None,
                csrf_token: None,
            },
            None => Self {
                method,
                path: raw,
                query: None,
                body: None,
                csrf_token: None,
            },
        }
    }

    #[must_use]
    pub fn with_query(mut self, query: impl Into<String>) -> Self {
        let query = query.into();
        if !query.is_empty() {
            self.query = Some(query);
        }
        self
    }

    #[must_use]
    pub fn with_body(mut self, body: impl Into<String>) -> Self {
        self.body = Some(body.into());
        self
    }

    #[must_use]
    pub fn with_csrf_token(mut self, token: impl Into<String>) -> Self {
        self.csrf_token = Some(token.into());
        self
    }

    /// Path plus `?query` when a query string is present.
    pub fn path_and_query(&self) -> String {
        match self.query.as_deref() {
            Some(query) if !query.is_empty() => format!("{}?{query}", self.path),
            _ => self.path.clone(),
        }
    }

    /// Validates a same-origin `/api/v1/` request, body limit, and CSRF token format.
    pub fn validated(
        method: Method,
        path_and_query: &str,
        body: Option<String>,
        csrf_token: Option<&str>,
        needs_csrf: bool,
    ) -> Result<Self, ApiClientError> {
        if !path_and_query.starts_with("/api/v1/")
            || path_and_query.contains(['\\', '#'])
            || path_and_query.chars().any(char::is_control)
            || path_and_query.len() > MAX_PATH_LEN
            || body
                .as_ref()
                .is_some_and(|value| value.len() > MAX_REQUEST_BODY_LEN)
        {
            return Err(ApiClientError::Request("invalid same-origin API request"));
        }
        let token = if needs_csrf {
            Some(
                csrf_token
                    .filter(|value| is_valid_csrf_token(value))
                    .ok_or(ApiClientError::Unauthenticated)?
                    .to_owned(),
            )
        } else {
            None
        };
        let mut request = Self::new(method, path_and_query);
        if let Some(body) = body {
            request = request.with_body(body);
        }
        if let Some(token) = token {
            request = request.with_csrf_token(token);
        }
        Ok(request)
    }
}

/// Checks that a browser CSRF token is a non-empty bounded ASCII identifier.
pub fn is_valid_csrf_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= MAX_CSRF_LEN
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}

/// Raw status and text body returned by a [`crate::Transport`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApiResponse {
    pub status: u16,
    pub body: String,
}

/// Raw status, optional `Content-Type`, and binary body returned by a [`crate::Transport`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApiBytesResponse {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}
