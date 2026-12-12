use crate::ServerError;
use gatehouse_oidc::OidcError;
use gatehouse_wire::ActorId;

/// Why an OIDC callback was refused, for the server's log only: the browser gets
/// `response`, which says nothing an unauthenticated caller could use.
#[derive(Debug, Clone, thiserror::Error)]
pub enum SignInRefusal {
    #[error("the callback carried no state cookie, or more than one")]
    MissingStateCookie,
    #[error("no sign-in is pending for this state: it expired, was used or predates a restart")]
    UnknownState,
    #[error("the state cookie belongs to another sign-in")]
    StateCookieMismatch,
    #[error("the sign-in was started more than ten minutes ago")]
    ExpiredState,
    #[error("{0}")]
    Provider(OidcError),
    #[error("issuer {issuer} subject {subject} is linked to no account")]
    SubjectNotLinked { issuer: String, subject: String },
    #[error("the account link could not be read: {0}")]
    LinkLookup(ServerError),
    #[error("user {user} could not be read: {error}")]
    UserLookup { user: ActorId, error: ServerError },
    #[error("user {0} is disabled")]
    UserDisabled(ActorId),
}

impl SignInRefusal {
    /// Stable across releases: operators search and alert on it.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::MissingStateCookie => "state_cookie_missing",
            Self::UnknownState => "state_unknown",
            Self::StateCookieMismatch => "state_cookie_mismatch",
            Self::ExpiredState => "state_expired",
            Self::Provider(OidcError::Unauthorized(refusal)) => refusal.code(),
            Self::Provider(OidcError::Unavailable(_)) => "provider_unavailable",
            Self::Provider(OidcError::Invalid(_)) => "provider_request_invalid",
            Self::SubjectNotLinked { .. } => "subject_not_linked",
            Self::LinkLookup(_) => "link_lookup_failed",
            Self::UserLookup { .. } => "user_lookup_failed",
            Self::UserDisabled(_) => "user_disabled",
        }
    }

    /// What the browser is told. Only a failed user read keeps its own status.
    #[must_use]
    pub const fn response(&self) -> ServerError {
        match self {
            Self::UserLookup { error, .. } => *error,
            _ => ServerError::Unauthenticated,
        }
    }
}
