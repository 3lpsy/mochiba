use super::tokens::{IssueToken, Token};
use crate::tokens::ApiTokens as _;
use mochiba_state::{Gatehouse, Principal, ServerError};

pub trait TokenDelegation {
    fn issue_delegated_token(
        &self,
        parent: &str,
        request: IssueToken,
        is_browser: bool,
    ) -> impl Future<Output = Result<String, ServerError>> + Send;
}

impl TokenDelegation for Gatehouse {
    async fn issue_delegated_token(
        &self,
        parent: &str,
        request: IssueToken,
        is_browser: bool,
    ) -> Result<String, ServerError> {
        let _guard = self.mutation.lock().await;
        let actor = self.authenticate(parent).await?;
        let (_, token): (_, Token) = self
            .document("tokens", &mochiba_state::digest(parent.as_bytes()))
            .await?;
        if is_browser && !token.is_browser {
            tracing::warn!(target: "gatehouse_server::auth::delegation",
                reason = "browser_token_required",
                "sign in again before creating browser-managed API tokens"
            );
            return Err(ServerError::Forbidden);
        }
        if !is_browser && request.expires_at > token.expires_at {
            tracing::warn!(target: "gatehouse_server::auth::delegation",
                reason = "delegation_exceeds_parent_expiry",
                "API token issuance rejected"
            );
            return Err(ServerError::Forbidden);
        }
        let requested = request.principal.clone();
        let child = if requested.actor_id == actor.actor_id {
            crate::tokens::issue_token_at_epoch(self, &actor, request, token.auth_epoch).await?
        } else {
            self.issue_token(&actor, request).await?
        };
        ensure_delegation_parent(self, parent, &requested, &child).await?;
        Ok(child)
    }
}

// A different Gatehouse process may reset or revoke the issuer during issuance.
async fn ensure_delegation_parent(
    server: &Gatehouse,
    parent: &str,
    requested: &Principal,
    child: &str,
) -> Result<(), ServerError> {
    let result = server.authenticate(parent).await.and_then(|current| {
        if current.is_admin
            || (current.actor_id == requested.actor_id
                && !requested.is_admin
                && requested.profiles.is_subset(&current.profiles)
                && requested.targets.is_subset(&current.targets))
        {
            Ok(())
        } else {
            Err(ServerError::Forbidden)
        }
    });
    if let Err(error) = result {
        let id = mochiba_state::digest(child.as_bytes());
        let (document, mut token): (_, Token) = server.document("tokens", &id).await?;
        token.revoked = true;
        server
            .save("tokens", &id, Some(document.revision), &token)
            .await?;
        tracing::warn!(target: "gatehouse_server::auth::delegation",
            reason = "delegation_parent_changed",
            "revoked unreturned token after issuer authorization changed"
        );
        return Err(error);
    }
    Ok(())
}
#[cfg(test)]
mod tests;
