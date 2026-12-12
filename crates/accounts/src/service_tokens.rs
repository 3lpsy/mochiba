use crate::{User, tokens::Token};
use gatehouse_wire::ActorId;
use mochiba_state::{
    Gatehouse, Principal, ServerError, change, digest, ensure_name, streams::AuthRevocationEvent,
};
use serde::{Deserialize, Serialize};

/// The token a declaration owns, keyed `<user>:<label>`, so a new value revokes exactly it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnedToken {
    digest: String,
}

pub trait ServiceTokens {
    /// Ensures a non-expiring API token for `user` whose secret is `secret`. Returns whether
    /// it wrote. A changed secret revokes the token the same declaration created before; a
    /// token revoked through the API stays revoked while the secret is unchanged.
    fn ensure_service_token(
        &self,
        actor: &Principal,
        user: ActorId,
        label: &str,
        secret: &str,
    ) -> impl Future<Output = Result<bool, ServerError>> + Send;
}

impl ServiceTokens for Gatehouse {
    async fn ensure_service_token(
        &self,
        actor: &Principal,
        user: ActorId,
        label: &str,
        secret: &str,
    ) -> Result<bool, ServerError> {
        actor.ensure_admin()?;
        ensure_name(label)?;
        if secret.len() < 32 || secret.len() > 256 {
            return Err(ServerError::Invalid);
        }
        let _guard = self.mutation.lock().await;
        let (_, account): (_, User) = self.document("users", &user.to_string()).await?;
        let id = digest(secret.as_bytes());
        let key = format!("{user}:{label}");
        let owned = self.store.get("service_tokens", &key).await?;
        let previous = owned
            .as_ref()
            .map(|document| serde_json::from_value::<OwnedToken>(document.value.clone()))
            .transpose()
            .map_err(|_| ServerError::Unavailable)?;
        if previous.as_ref().is_some_and(|token| token.digest == id) {
            return Ok(false);
        }
        // A value that ever named another token is refused, so a revoked secret never returns.
        if self.store.get("tokens", &id).await?.is_some() {
            return Err(ServerError::Conflict);
        }
        let token = Token {
            auth_epoch: account.auth_epoch,
            is_browser: false,
            principal: account.principal,
            expires_at: u64::MAX,
            revoked: false,
            is_service: true,
            label: Some(label.to_owned()),
        };
        let mut changes = vec![
            change("tokens", &id, None, &token)?,
            change("api_tokens", &format!("{user}:{id}"), None, &id)?,
            change(
                "service_tokens",
                &key,
                owned.as_ref().map(|document| document.revision),
                &OwnedToken { digest: id },
            )?,
        ];
        let revoked = match previous {
            Some(previous) => match self.store.get("tokens", &previous.digest).await? {
                Some(document) => {
                    let mut old: Token = serde_json::from_value(document.value)
                        .map_err(|_| ServerError::Unavailable)?;
                    old.revoked = true;
                    changes.push(change(
                        "tokens",
                        &previous.digest,
                        Some(document.revision),
                        &old,
                    )?);
                    Some(previous.digest)
                }
                None => None,
            },
            None => None,
        };
        self.store.apply(changes).await?;
        if let Some(token_digest) = revoked {
            self.streams
                .publish_revocation(AuthRevocationEvent::TokenRevoked { token_digest });
        }
        tracing::info!(target: "gatehouse_server::auth::tokens", actor_id = %user, label, "service token ensured");
        Ok(true)
    }
}
