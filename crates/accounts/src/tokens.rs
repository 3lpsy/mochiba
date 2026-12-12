mod issuance;
use issuance::issue_scoped_token;
pub(crate) use issuance::{
    issue_browser_token, issue_browser_token_at_epoch, issue_token_at_epoch,
};

use super::accounts::User;
use gatehouse_wire::{ActorId, EnsureValid};
use mochiba_state::{
    Gatehouse, Principal, ServerError, change, digest, now, streams::AuthRevocationEvent,
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(crate) struct Token {
    #[serde(default)]
    pub auth_epoch: u64,
    #[serde(default)]
    pub is_browser: bool,
    pub principal: Principal,
    pub expires_at: u64,
    pub revoked: bool,
    /// A seeded service token never expires and carries the user's current rights.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_service: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssueToken {
    pub principal: Principal,
    pub expires_at: u64,
}

pub trait ApiTokens {
    /// Bootstrap is insert-only and cannot restore an existing user's revoked rights.
    fn bootstrap(
        &self,
        actor: ActorId,
        secret: &str,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn authenticate(
        &self,
        secret: &str,
    ) -> impl Future<Output = Result<Principal, ServerError>> + Send;
    fn authenticate_digest(
        &self,
        token_digest: &str,
    ) -> impl Future<Output = Result<Principal, ServerError>> + Send;
    fn issue_token(
        &self,
        actor: &Principal,
        request: IssueToken,
    ) -> impl Future<Output = Result<String, ServerError>> + Send;
    fn revoke_token(
        &self,
        actor: &Principal,
        id: &str,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl ApiTokens for Gatehouse {
    async fn bootstrap(&self, actor: ActorId, secret: &str) -> Result<(), ServerError> {
        actor.ensure_valid().map_err(|_| ServerError::Invalid)?;
        if secret.len() < 32 || secret.len() > 256 {
            return Err(ServerError::Invalid);
        }
        let _guard = self.mutation.lock().await;
        if !self
            .store
            .list_page("users", None, 1)
            .await?
            .documents
            .is_empty()
        {
            return Ok(());
        }
        let principal = Principal {
            actor_id: actor,
            is_admin: true,
            profiles: std::collections::BTreeSet::new(),
            targets: std::collections::BTreeSet::new(),
        };
        let user = User {
            auth_epoch: 0,
            principal: principal.clone(),
            username: "bootstrap".into(),
            password_hash: None,
            enabled: true,
        };
        self.store
            .apply(vec![
                change("users", &actor.to_string(), None, &user)?,
                change(
                    "tokens",
                    &digest(secret.as_bytes()),
                    None,
                    &Token {
                        auth_epoch: 0,
                        is_browser: false,
                        principal,
                        expires_at: now() + 86400,
                        revoked: false,
                        is_service: false,
                        label: None,
                    },
                )?,
            ])
            .await?;
        Ok(())
    }

    async fn authenticate(&self, secret: &str) -> Result<Principal, ServerError> {
        if secret.len() < 32 || secret.len() > 256 {
            return Err(ServerError::Unauthenticated);
        }
        self.authenticate_digest(&digest(secret.as_bytes())).await
    }

    async fn authenticate_digest(&self, token_digest: &str) -> Result<Principal, ServerError> {
        if token_digest.len() != 64 || !token_digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ServerError::Unauthenticated);
        }
        let (_, token): (_, Token) = self.document("tokens", token_digest).await.map_err(|_| {
            tracing::debug!(target: "gatehouse_server::auth::tokens",
                reason = "token_or_account_not_found",
                "authentication rejected"
            );
            ServerError::Unauthenticated
        })?;
        if token.revoked || token.expires_at <= now() {
            tracing::debug!(target: "gatehouse_server::auth::tokens",
                reason = if token.revoked {
                    "token_revoked"
                } else {
                    "token_expired"
                },
                "authentication rejected"
            );
            return Err(ServerError::Unauthenticated);
        }
        let (_, user): (_, User) = self
            .document("users", &token.principal.actor_id.to_string())
            .await
            .map_err(|_| {
                tracing::debug!(target: "gatehouse_server::auth::tokens",
                    reason = "token_or_account_not_found",
                    "authentication rejected"
                );
                ServerError::Unauthenticated
            })?;
        if !user.enabled || token.auth_epoch != user.auth_epoch {
            tracing::debug!(target: "gatehouse_server::auth::tokens",
                reason = if user.enabled {
                    "token_auth_epoch_changed"
                } else {
                    "account_disabled"
                },
                "authentication rejected"
            );
            return Err(ServerError::Unauthenticated);
        }
        let mut principal = if token.is_service {
            user.principal.clone()
        } else {
            token.principal
        };
        principal.is_admin &= user.principal.is_admin;
        if !user.principal.is_admin {
            principal
                .profiles
                .retain(|id| user.principal.profiles.contains(id));
            principal
                .targets
                .retain(|id| user.principal.targets.contains(id));
        }
        Ok(principal)
    }

    async fn issue_token(
        &self,
        actor: &Principal,
        request: IssueToken,
    ) -> Result<String, ServerError> {
        issue_scoped_token(self, actor, request, true, None).await
    }

    async fn revoke_token(&self, actor: &Principal, id: &str) -> Result<(), ServerError> {
        {
            let _guard = self.mutation.lock().await;
            let (doc, mut token): (_, Token) = self.document("tokens", id).await?;
            if !actor.is_admin && actor.actor_id != token.principal.actor_id {
                return Err(ServerError::Forbidden);
            }
            token.revoked = true;
            self.save("tokens", id, Some(doc.revision), &token).await?;
        }
        self.streams
            .publish_revocation(AuthRevocationEvent::TokenRevoked {
                token_digest: id.to_owned(),
            });
        Ok(())
    }
}

pub fn mint() -> Result<String, ServerError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| ServerError::Unavailable)?;
    Ok(hex::encode(bytes))
}
