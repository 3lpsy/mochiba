use super::tokens::IssueToken;
use argon2::{Argon2, PasswordVerifier, password_hash::PasswordHash};
use mochiba_state::{
    Gatehouse, Principal, ServerError, change, ensure_name, now, streams::AuthRevocationEvent,
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub struct User {
    #[serde(default)]
    pub auth_epoch: u64,
    pub principal: Principal,
    pub username: String,
    pub(crate) password_hash: Option<String>,
    pub enabled: bool,
}
impl User {
    pub fn is_password_set(&self) -> bool {
        self.password_hash.is_some()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateUser {
    pub principal: Principal,
    pub username: String,
    pub password: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    pub username: String,
    pub password: String,
}
pub trait UserAccounts {
    fn create_user(
        &self,
        actor: &Principal,
        request: CreateUser,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn login(&self, request: Login) -> impl Future<Output = Result<String, ServerError>> + Send;
    fn set_user(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
        principal: Principal,
        enabled: bool,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl UserAccounts for Gatehouse {
    async fn create_user(&self, actor: &Principal, request: CreateUser) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        ensure_name(&request.username)?;
        request.principal.ensure_valid()?;
        let password_hash = match request.password {
            Some(password) => {
                if password.len() < 12 || password.len() > 1024 {
                    return Err(ServerError::Invalid);
                }
                Some(super::password::hash(password).await?)
            }
            None => None,
        };
        let id = request.principal.actor_id.to_string();
        if self
            .store
            .get("usernames", &request.username)
            .await?
            .is_some()
        {
            return Err(ServerError::UsernameTaken);
        }
        let user = User {
            auth_epoch: 0,
            principal: request.principal,
            username: request.username.clone(),
            password_hash,
            enabled: true,
        };
        self.store
            .apply(vec![
                change("users", &id, None, &user)?,
                change("usernames", &request.username, None, &id)?,
            ])
            .await?;
        Ok(())
    }

    async fn login(&self, request: Login) -> Result<String, ServerError> {
        if !self.is_local_login_enabled {
            tracing::warn!(target: "gatehouse_server::auth::accounts", reason = "local_login_disabled", "login rejected");
            return Err(ServerError::Forbidden);
        }
        ensure_name(&request.username)?;
        if request.password.len() > 1024 {
            return Err(ServerError::Invalid);
        }
        let _guard = self.mutation.lock().await;
        let (_, id): (_, String) = self
            .document("usernames", &request.username)
            .await
            .map_err(|_| {
                tracing::warn!(target: "gatehouse_server::auth::accounts", reason = "account_lookup_failed", "login rejected");
                ServerError::Unauthenticated
            })?;
        let attempt = self.store.get("login_attempts", &request.username).await?;
        let next = attempt
            .as_ref()
            .and_then(|d| d.value.as_u64())
            .unwrap_or_default();
        if next > now() {
            tracing::warn!(target: "gatehouse_server::auth::accounts", reason = "login_rate_limited", "login rejected");
            return Err(ServerError::Unauthenticated);
        }
        self.save(
            "login_attempts",
            &request.username,
            attempt.as_ref().map(|d| d.revision),
            &(now() + 2),
        )
        .await?;
        let (_, user): (_, User) = self.document("users", &id).await.map_err(|_| {
            tracing::warn!(target: "gatehouse_server::auth::accounts", reason = "account_lookup_failed", "login rejected");
            ServerError::Unauthenticated
        })?;
        if !user.enabled {
            tracing::warn!(target: "gatehouse_server::auth::accounts", reason = "account_disabled", "login rejected");
            return Err(ServerError::Unauthenticated);
        }
        let encoded = user.password_hash.ok_or_else(|| {
            tracing::warn!(target: "gatehouse_server::auth::accounts", reason = "password_login_unavailable", "login rejected");
            ServerError::Unauthenticated
        })?;
        tokio::task::spawn_blocking(move || {
            let hash = PasswordHash::new(&encoded).map_err(|_| {
                tracing::warn!(target: "gatehouse_server::auth::accounts", reason = "account_lookup_failed", "login rejected");
                ServerError::Unauthenticated
            })?;
            Argon2::default()
                .verify_password(request.password.as_bytes(), &hash)
                .map_err(|_| {
                    tracing::warn!(target: "gatehouse_server::auth::accounts", reason = "invalid_credentials", "login rejected");
                    ServerError::Unauthenticated
                })
        })
        .await
        .map_err(|_| ServerError::Unavailable)??;
        let token = crate::tokens::issue_browser_token_at_epoch(
            self,
            &user.principal,
            IssueToken {
                principal: user.principal.clone(),
                expires_at: now() + 3600,
            },
            user.auth_epoch,
        )
        .await?;
        tracing::info!(target: "gatehouse_server::auth::accounts", actor_id = %user.principal.actor_id, "login accepted");
        Ok(token)
    }

    async fn set_user(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
        principal: Principal,
        enabled: bool,
    ) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        principal.ensure_valid()?;
        let (doc, mut user): (_, User) = self.document("users", id).await?;
        if doc.revision != revision || principal.actor_id != user.principal.actor_id {
            return Err(ServerError::Conflict);
        }
        let actor_id = user.principal.actor_id;
        user.principal = principal;
        user.enabled = enabled;
        self.save("users", id, Some(revision), &user).await?;
        self.streams
            .publish_revocation(AuthRevocationEvent::ActorRevoked { actor_id });
        Ok(())
    }
}
