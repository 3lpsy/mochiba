use crate::{Gatehouse, ServerError, SignInRefusal};
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

pub struct OidcState {
    provider: gatehouse_oidc::OidcProvider,
    pending: Mutex<BTreeMap<String, Pending>>,
}
struct Pending {
    cookie: String,
    created: Instant,
    authorization: gatehouse_oidc::PendingAuthorization,
}
impl Gatehouse {
    pub fn oidc(&self) -> Option<&OidcState> {
        self.oidc.as_deref()
    }

    #[must_use]
    pub fn with_oidc(mut self, provider: gatehouse_oidc::OidcProvider) -> Self {
        self.oidc = Some(Arc::new(OidcState {
            provider,
            pending: Mutex::new(BTreeMap::new()),
        }));
        self
    }
}

impl OidcState {
    pub async fn begin(&self, cookie: &str) -> Result<String, ServerError> {
        let mut pending = self.pending.lock().await;
        pending.retain(|_, entry| entry.created.elapsed() < Duration::from_mins(10));
        if pending.len() >= 128 {
            return Err(ServerError::Unavailable);
        }
        let authorization = self
            .provider
            .begin()
            .map_err(|_| ServerError::Unavailable)?;
        pending.insert(
            authorization.state,
            Pending {
                cookie: cookie.to_owned(),
                created: Instant::now(),
                authorization: authorization.pending,
            },
        );
        Ok(authorization.url)
    }
    /// Consumes the pending sign-in; the caller logs the refusal and answers every one alike.
    pub async fn finish(
        &self,
        state: &str,
        code: &str,
        cookie: &str,
    ) -> Result<gatehouse_oidc::ExternalIdentity, SignInRefusal> {
        let pending = {
            let mut entries = self.pending.lock().await;
            let entry = entries.get(state).ok_or(SignInRefusal::UnknownState)?;
            if entry.cookie != cookie {
                return Err(SignInRefusal::StateCookieMismatch);
            }
            if entry.created.elapsed() >= Duration::from_mins(10) {
                return Err(SignInRefusal::ExpiredState);
            }
            entries.remove(state).ok_or(SignInRefusal::UnknownState)?
        };
        self.provider
            .finish(code, pending.authorization)
            .await
            .map_err(SignInRefusal::Provider)
    }
}
