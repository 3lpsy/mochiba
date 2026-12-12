use crate::{IssueToken, User, tokens::issue_browser_token};
use mochiba_state::{
    Gatehouse, Principal, ServerError, SignInRefusal, change, digest, now, oidc::OidcState,
};

pub trait OidcAccounts {
    fn link_oidc(
        &self,
        actor: &Principal,
        issuer: &str,
        subject: &str,
        user_id: gatehouse_wire::ActorId,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    /// Removes a link; signing in with that identity then fails until it is linked again.
    fn unlink_oidc(
        &self,
        actor: &Principal,
        issuer: &str,
        subject: &str,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    /// The user an identity is linked to, for administrators and declarative setup.
    fn oidc_link(
        &self,
        actor: &Principal,
        issuer: &str,
        subject: &str,
    ) -> impl Future<Output = Result<Option<gatehouse_wire::ActorId>, ServerError>> + Send;
    fn oidc_session(
        &self,
        state: &str,
        code: &str,
        cookie: Option<&str>,
    ) -> impl Future<Output = Result<String, ServerError>> + Send;
}

impl OidcAccounts for Gatehouse {
    async fn link_oidc(
        &self,
        actor: &Principal,
        issuer: &str,
        subject: &str,
        user_id: gatehouse_wire::ActorId,
    ) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        ensure_identity(issuer, subject)?;
        let link = link_id(issuer, subject)?;
        // Repeating a link is a no-op; a link to another user is never moved implicitly.
        if let Some(document) = self.store.get("oidc_links", &link).await? {
            let linked: gatehouse_wire::ActorId =
                serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
            return if linked == user_id {
                Ok(())
            } else {
                Err(ServerError::Conflict)
            };
        }
        let (_, user): (_, User) = self.document("users", &user_id.to_string()).await?;
        if !user.enabled {
            return Err(ServerError::Forbidden);
        }
        self.store
            .apply(vec![change("oidc_links", &link, None, &user_id)?])
            .await?;
        Ok(())
    }

    async fn unlink_oidc(
        &self,
        actor: &Principal,
        issuer: &str,
        subject: &str,
    ) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        ensure_identity(issuer, subject)?;
        let link = link_id(issuer, subject)?;
        let document = self
            .store
            .get("oidc_links", &link)
            .await?
            .ok_or(ServerError::NotFound)?;
        self.store
            .apply(vec![gatehouse_store::Change {
                kind: "oidc_links".into(),
                id: link,
                expected_revision: Some(document.revision),
                value: None,
            }])
            .await?;
        tracing::info!(target: "gatehouse_server::auth::oidc", actor_id = %actor.actor_id, "OIDC link removed");
        Ok(())
    }

    async fn oidc_link(
        &self,
        actor: &Principal,
        issuer: &str,
        subject: &str,
    ) -> Result<Option<gatehouse_wire::ActorId>, ServerError> {
        actor.ensure_admin()?;
        ensure_identity(issuer, subject)?;
        self.store
            .get("oidc_links", &link_id(issuer, subject)?)
            .await?
            .map(|document| serde_json::from_value(document.value))
            .transpose()
            .map_err(|_| ServerError::Unavailable)
    }

    async fn oidc_session(
        &self,
        state: &str,
        code: &str,
        cookie: Option<&str>,
    ) -> Result<String, ServerError> {
        if state.len() > 512 || code.len() > 8192 {
            return Err(ServerError::Invalid);
        }
        let oidc = self.oidc().ok_or(ServerError::NotFound)?;
        let user = match sign_in(self, oidc, state, code, cookie).await {
            Ok(user) => user,
            Err(refusal) => {
                tracing::warn!(
                    reason = refusal.code(),
                    detail = %refusal,
                    "OIDC sign-in refused"
                );
                return Err(refusal.response());
            }
        };
        issue_browser_token(
            self,
            &user.principal,
            IssueToken {
                principal: user.principal.clone(),
                expires_at: now() + 3600,
            },
        )
        .await
    }
}

async fn sign_in(
    server: &Gatehouse,
    oidc: &OidcState,
    state: &str,
    code: &str,
    cookie: Option<&str>,
) -> Result<User, SignInRefusal> {
    let cookie = cookie.ok_or(SignInRefusal::MissingStateCookie)?;
    let external = oidc.finish(state, code, cookie).await?;
    linked_user(server, &external.issuer, &external.subject).await
}

/// The enabled user an identity is linked to. The refusal names the issuer and subject:
/// that pair is what an operator links, and it identifies, it does not authenticate.
pub(crate) async fn linked_user(
    server: &Gatehouse,
    issuer: &str,
    subject: &str,
) -> Result<User, SignInRefusal> {
    let link = link_id(issuer, subject).map_err(SignInRefusal::LinkLookup)?;
    let (_, user_id): (_, gatehouse_wire::ActorId) =
        match server.document("oidc_links", &link).await {
            Ok(document) => document,
            Err(ServerError::NotFound) => {
                return Err(SignInRefusal::SubjectNotLinked {
                    issuer: issuer.to_owned(),
                    subject: subject.to_owned(),
                });
            }
            Err(error) => return Err(SignInRefusal::LinkLookup(error)),
        };
    let (_, user): (_, User) = server
        .document("users", &user_id.to_string())
        .await
        .map_err(|error| SignInRefusal::UserLookup {
            user: user_id,
            error,
        })?;
    if !user.enabled {
        return Err(SignInRefusal::UserDisabled(user_id));
    }
    Ok(user)
}
fn ensure_identity(issuer: &str, subject: &str) -> Result<(), ServerError> {
    if issuer.len() > 2048 || subject.is_empty() || subject.len() > 512 || subject.contains('\0') {
        return Err(ServerError::Invalid);
    }
    let url = url::Url::parse(issuer).map_err(|_| ServerError::Invalid)?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(ServerError::Invalid);
    }
    Ok(())
}
fn link_id(issuer: &str, subject: &str) -> Result<String, ServerError> {
    Ok(digest(
        &serde_json::to_vec(&(issuer, subject)).map_err(|_| ServerError::Invalid)?,
    ))
}
#[cfg(test)]
mod tests;
