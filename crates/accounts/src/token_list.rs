use super::tokens::Token;
use mochiba_state::{Gatehouse, Principal, ServerError};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct TokenSummary {
    pub id: String,
    pub principal: Principal,
    /// Absent for a service token, which never expires.
    pub expires_at: Option<u64>,
    pub revoked: bool,
    pub is_service: bool,
    pub label: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct TokenPage {
    pub server_time: u64,
    pub items: Vec<TokenSummary>,
    pub next: Option<String>,
}
pub trait TokenList {
    /// Only explicitly issued API tokens are indexed; login and bootstrap tokens stay private.
    fn api_tokens(
        &self,
        actor: &Principal,
        after: Option<&str>,
        limit: u64,
    ) -> impl Future<Output = Result<TokenPage, ServerError>> + Send;
}

impl TokenList for Gatehouse {
    async fn api_tokens(
        &self,
        actor: &Principal,
        after: Option<&str>,
        limit: u64,
    ) -> Result<TokenPage, ServerError> {
        if !(1..=100).contains(&limit)
            || after.is_some_and(|id| id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(ServerError::Invalid);
        }
        let (_, user): (_, super::accounts::User) =
            self.document("users", &actor.actor_id.to_string()).await?;
        let prefix = format!("{}:", actor.actor_id);
        let cursor = after.map(|id| format!("{prefix}{id}"));
        let page = self
            .store
            .list_prefix("api_tokens", &prefix, cursor.as_deref(), limit)
            .await?;
        let mut items = Vec::new();
        for document in page.documents {
            let id: String =
                serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
            let (_, token): (_, Token) = self.document("tokens", &id).await?;
            if token.principal.actor_id != actor.actor_id {
                return Err(ServerError::Forbidden);
            }
            items.push(TokenSummary {
                id,
                principal: if token.is_service {
                    user.principal.clone()
                } else {
                    token.principal
                },
                expires_at: (!token.is_service).then_some(token.expires_at),
                revoked: token.revoked || token.auth_epoch != user.auth_epoch,
                is_service: token.is_service,
                label: token.label,
            });
        }
        Ok(TokenPage {
            server_time: mochiba_state::now(),
            items,
            next: page
                .next
                .and_then(|id| id.strip_prefix(&prefix).map(str::to_owned)),
        })
    }
}
