use thiserror::Error;

#[derive(Debug, Error)]
pub enum ControlError {
    #[error("enrollment is pending; the private request is saved for retry")]
    EnrollmentPending,
    #[error("control replay journal could not be persisted")]
    Persistence,
    #[error("control-plane configuration or message is invalid")]
    Invalid,
    #[error("control-plane authorization rejected")]
    Unauthorized,
    #[error("control-plane state conflict")]
    Conflict,
    #[error("control-plane connection unavailable")]
    Unavailable,
    #[error("control-plane replay buffer exhausted")]
    Backpressure,
    #[error("assignment dispatch failed")]
    Dispatch,
}
