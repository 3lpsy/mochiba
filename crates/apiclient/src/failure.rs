use crate::{ApiClientError, ApiRequest, Method};

/// Failure metadata handed to [`crate::Transport::report`]; the reporter redacts sensitive fields.
#[derive(Debug)]
pub struct ApiFailure<'a> {
    pub method: Method,
    pub path: &'a str,
    pub query: Option<&'a str>,
    pub error: &'a ApiClientError,
    /// Raw response body when the server answered.
    pub body: Option<&'a str>,
}

impl ApiFailure<'_> {
    /// Path with the query string it was sent with.
    pub fn url(&self) -> String {
        match self.query {
            Some(query) if !query.is_empty() => format!("{}?{query}", self.path),
            _ => self.path.to_owned(),
        }
    }

    /// Classifies where the failure arose: `server`, `transport`, or `local`.
    pub const fn kind(&self) -> &'static str {
        if self.error.status().is_some() {
            return "server";
        }
        match self.error {
            ApiClientError::Transport(_) => "transport",
            _ => "local",
        }
    }
}

/// Request metadata retained while the request moves into `Transport::send`.
pub(crate) struct Sent {
    method: Method,
    path: String,
    query: Option<String>,
}

impl Sent {
    pub(crate) fn of(request: &ApiRequest) -> Self {
        Self {
            method: request.method,
            path: request.path.clone(),
            query: request.query.clone(),
        }
    }

    pub(crate) fn failure<'a>(
        &'a self,
        error: &'a ApiClientError,
        body: Option<&'a str>,
    ) -> ApiFailure<'a> {
        ApiFailure {
            method: self.method,
            path: &self.path,
            query: self.query.as_deref(),
            error,
            body,
        }
    }
}
