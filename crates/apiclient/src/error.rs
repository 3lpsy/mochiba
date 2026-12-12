/// Failure returned by [`crate::ApiClient`] methods.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ApiClientError {
    /// 401: browser session is absent or expired.
    #[error("Sign in to continue.")]
    Unauthenticated,
    /// 403: caller is signed in but lacks access.
    #[error("You do not have access to this action.")]
    Forbidden,
    /// 404: requested resource does not exist.
    #[error("This item is unavailable.")]
    NotFound,
    /// 409: optimistic revision conflict or busy resource.
    #[error("This item changed. Refresh before retrying.")]
    Conflict,
    /// 410: backing session runtime is no longer available.
    #[error("This session runtime is no longer available. Open a new session.")]
    RuntimeUnavailable,
    /// 501: operation is unsupported on the target runtime.
    #[error("This operation is unavailable on this runtime.")]
    Unsupported,
    /// 400, 413, or 422 returned by the server.
    #[error("Check the request and try again.")]
    InvalidStatus(u16),
    /// Request refused locally before sending.
    #[error("Check the request and try again.")]
    Request(&'static str),
    /// Other non-2xx server status.
    #[error("Cannot reach the server. Your draft has been kept.")]
    Http { status: u16 },
    /// Response exceeded the size limit, was not UTF-8, or failed JSON decoding.
    #[error("The server returned an invalid response.")]
    Decode(String),
    /// Network or fetch failure before an HTTP response arrived.
    #[error("Cannot reach the server. Your draft has been kept.")]
    Transport(String),
    /// Host build stub invoked outside a browser.
    #[error("This request requires a browser.")]
    BrowserRequired,
}

impl ApiClientError {
    /// Maps a non-2xx HTTP status code into the client's error taxonomy.
    pub const fn from_status(status: u16) -> Self {
        match status {
            401 => Self::Unauthenticated,
            403 => Self::Forbidden,
            404 => Self::NotFound,
            409 => Self::Conflict,
            410 => Self::RuntimeUnavailable,
            501 => Self::Unsupported,
            400 | 413 | 422 => Self::InvalidStatus(status),
            _ => Self::Http { status },
        }
    }

    /// HTTP status code when the server answered.
    pub const fn status(&self) -> Option<u16> {
        match self {
            Self::Unauthenticated => Some(401),
            Self::Forbidden => Some(403),
            Self::NotFound => Some(404),
            Self::Conflict => Some(409),
            Self::RuntimeUnavailable => Some(410),
            Self::Unsupported => Some(501),
            Self::InvalidStatus(status) | Self::Http { status } => Some(*status),
            Self::Request(_) | Self::Decode(_) | Self::Transport(_) | Self::BrowserRequired => None,
        }
    }

    /// 401, 403, and 501 are expected access or capability states, not telemetry bugs.
    pub const fn is_reported(&self) -> bool {
        !matches!(
            self,
            Self::Unauthenticated | Self::Forbidden | Self::Unsupported
        )
    }

    pub const fn is_unauthenticated(&self) -> bool {
        matches!(self, Self::Unauthenticated)
    }

    pub const fn is_forbidden(&self) -> bool {
        matches!(self, Self::Forbidden)
    }

    pub const fn is_not_found(&self) -> bool {
        matches!(self, Self::NotFound)
    }

    pub const fn is_conflict(&self) -> bool {
        matches!(self, Self::Conflict)
    }
}
