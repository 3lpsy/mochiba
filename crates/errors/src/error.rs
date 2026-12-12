use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
#[derive(Debug, Clone, Copy, thiserror::Error)]
pub enum ServerError {
    #[error("invalid request")]
    Invalid,
    #[error("authentication required")]
    Unauthenticated,
    #[error("access denied")]
    Forbidden,
    #[error("resource unavailable")]
    NotFound,
    #[error("revision or state conflict")]
    Conflict,
    #[error("username is taken")]
    UsernameTaken,
    #[error("session runtime is no longer available; open a new session")]
    RuntimeUnavailable,
    #[error("remote asset refresh failed")]
    AssetRefreshFailed,
    #[error("too many requests")]
    TooManyRequests,
    #[error("too many requests")]
    RateLimited,
    #[error("payload too large")]
    PayloadTooLarge,
    #[error("operation unsupported on this runtime")]
    Unsupported,
    #[error("service unavailable")]
    Unavailable,
}
impl From<gatehouse_store::StoreError> for ServerError {
    fn from(error: gatehouse_store::StoreError) -> Self {
        match error {
            gatehouse_store::StoreError::Invalid(_) => Self::Invalid,
            gatehouse_store::StoreError::Conflict => Self::Conflict,
            gatehouse_store::StoreError::Database
            | gatehouse_store::StoreError::Connect(_)
            | gatehouse_store::StoreError::Migration(_)
            | gatehouse_store::StoreError::Copy(_) => Self::Unavailable,
        }
    }
}
impl IntoResponse for ServerError {
    fn into_response(self) -> Response {
        let status = match self {
            Self::Invalid => StatusCode::BAD_REQUEST,
            Self::Unauthenticated => StatusCode::UNAUTHORIZED,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Conflict | Self::UsernameTaken => StatusCode::CONFLICT,
            Self::RuntimeUnavailable => StatusCode::GONE,
            Self::AssetRefreshFailed => StatusCode::BAD_GATEWAY,
            Self::TooManyRequests | Self::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            Self::PayloadTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Self::Unsupported => StatusCode::NOT_IMPLEMENTED,
            Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        };
        let mut response =
            (status, Json(serde_json::json!({"error":self.to_string()}))).into_response();
        response.extensions_mut().insert(self);
        response
    }
}

impl From<gatehouse_vault::VaultError> for ServerError {
    fn from(error: gatehouse_vault::VaultError) -> Self {
        match error {
            gatehouse_vault::VaultError::Denied | gatehouse_vault::VaultError::Expired => {
                Self::Forbidden
            }
            gatehouse_vault::VaultError::Invalid(_) => Self::Invalid,
            gatehouse_vault::VaultError::Conflict => Self::Conflict,
            gatehouse_vault::VaultError::Missing => Self::NotFound,
            gatehouse_vault::VaultError::Store(store) => store.into(),
            _ => Self::Unavailable,
        }
    }
}
