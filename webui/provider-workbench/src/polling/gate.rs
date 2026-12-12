use dioxus::prelude::*;
use gatehouse_webui_api::ApiError;
use gatehouse_wire::SessionId;
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
pub struct PollGate {
    pub reauthenticate: Signal<bool>,
    pub unavailable: Signal<BTreeSet<SessionId>>,
}
impl PollGate {
    pub async fn wait(self, session: Option<SessionId>) {
        while (self.reauthenticate)()
            || session.is_some_and(|id| self.unavailable.read().contains(&id))
        {
            gloo_timers::future::TimeoutFuture::new(250).await;
        }
    }
    /// Resolves once no sign-in is pending. Peeks, so a caller's scope is not subscribed.
    pub async fn signed_in(self) {
        while *self.reauthenticate.peek() {
            gloo_timers::future::TimeoutFuture::new(250).await;
        }
    }
    pub fn failed(self, session: Option<SessionId>, error: ApiError) {
        self.apply(session, disposition(error));
    }
    pub fn command_failed(self, session: SessionId, error: ApiError) {
        self.apply(Some(session), command_disposition(error));
    }
    fn apply(mut self, session: Option<SessionId>, outcome: Disposition) {
        match outcome {
            Disposition::SignIn => self.reauthenticate.set(true),
            Disposition::Unavailable => {
                if let Some(id) = session {
                    self.unavailable.write().insert(id);
                }
            }
            Disposition::Retry => {}
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Disposition {
    SignIn,
    Unavailable,
    Retry,
}
// A pending receipt may not exist yet while its command POST is still being accepted.
pub(super) fn command_disposition(error: ApiError) -> Disposition {
    if error == ApiError::NotFound {
        Disposition::Retry
    } else {
        disposition(error)
    }
}
pub(super) fn disposition(error: ApiError) -> Disposition {
    match error {
        ApiError::Unauthenticated => Disposition::SignIn,
        ApiError::Forbidden | ApiError::NotFound | ApiError::RuntimeUnavailable => {
            Disposition::Unavailable
        }
        _ => Disposition::Retry,
    }
}
