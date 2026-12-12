use super::gate::{Disposition, disposition};
use gatehouse_webui_api::ApiError;
#[test]
fn polling_distinguishes_expired_login_missing_sessions_and_network_failures() {
    assert_eq!(disposition(ApiError::Unauthenticated), Disposition::SignIn);
    for error in [
        ApiError::Forbidden,
        ApiError::NotFound,
        ApiError::RuntimeUnavailable,
    ] {
        assert_eq!(disposition(error), Disposition::Unavailable);
    }
    assert_eq!(disposition(ApiError::Unavailable), Disposition::Retry);
}

#[test]
fn missing_pending_command_receipt_keeps_session_event_polling_alive() {
    assert_eq!(
        super::gate::command_disposition(ApiError::NotFound),
        Disposition::Retry
    );
    assert_eq!(disposition(ApiError::NotFound), Disposition::Unavailable);
    assert_eq!(
        super::gate::command_disposition(ApiError::Unauthenticated),
        Disposition::SignIn
    );
    for error in [ApiError::Forbidden, ApiError::RuntimeUnavailable] {
        assert_eq!(
            super::gate::command_disposition(error),
            Disposition::Unavailable
        );
    }
}
