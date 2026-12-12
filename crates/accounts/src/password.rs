use super::accounts::User;
use argon2::{
    Argon2, PasswordHasher, PasswordVerifier,
    password_hash::{PasswordHash, SaltString},
};
use mochiba_state::{Gatehouse, Principal, ServerError, streams::AuthRevocationEvent};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangePassword {
    pub current_password: Option<String>,
    pub new_password: String,
}
pub trait PasswordChange {
    fn change_password(
        &self,
        actor: &Principal,
        id: &str,
        request: ChangePassword,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl PasswordChange for Gatehouse {
    async fn change_password(
        &self,
        actor: &Principal,
        id: &str,
        request: ChangePassword,
    ) -> Result<(), ServerError> {
        let owner = id
            .parse::<gatehouse_wire::ActorId>()
            .map_err(|_| ServerError::Invalid)?;
        if owner != actor.actor_id && !actor.is_admin {
            return Err(ServerError::Forbidden);
        }
        if !(12..=1024).contains(&request.new_password.len())
            || request
                .current_password
                .as_ref()
                .is_some_and(|value| value.len() > 1024)
        {
            return Err(ServerError::Invalid);
        }
        {
            let _guard = self.mutation.lock().await;
            let (document, mut user): (_, User) = self.document("users", id).await?;
            if owner == actor.actor_id {
                ensure_password_attempt(self, id).await?;
                let current = request.current_password.ok_or(ServerError::Forbidden)?;
                let hash = user.password_hash.clone().ok_or(ServerError::Forbidden)?;
                verify(current, hash).await?;
            }
            user.password_hash = Some(hash(request.new_password).await?);
            user.auth_epoch = user
                .auth_epoch
                .checked_add(1)
                .ok_or(ServerError::Unavailable)?;
            self.save("users", id, Some(document.revision), &user)
                .await?;
        }
        self.streams
            .publish_revocation(AuthRevocationEvent::ActorRevoked { actor_id: owner });
        Ok(())
    }
}

async fn ensure_password_attempt(server: &Gatehouse, id: &str) -> Result<(), ServerError> {
    let prior = server.store.get("password_attempts", id).await?;
    let now = mochiba_state::now();
    if prior
        .as_ref()
        .and_then(|doc| doc.value.as_u64())
        .is_some_and(|until| until > now)
    {
        return Err(ServerError::Forbidden);
    }
    server
        .save(
            "password_attempts",
            id,
            prior.map(|doc| doc.revision),
            &(now + 2),
        )
        .await
}
pub(super) async fn hash(password: String) -> Result<String, ServerError> {
    tokio::task::spawn_blocking(move || {
        let mut entropy = [0u8; 16];
        getrandom::fill(&mut entropy).map_err(|_| ServerError::Unavailable)?;
        let salt = SaltString::encode_b64(&entropy).map_err(|_| ServerError::Unavailable)?;
        Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map(|hash| hash.to_string())
            .map_err(|_| ServerError::Unavailable)
    })
    .await
    .map_err(|_| ServerError::Unavailable)?
}
async fn verify(password: String, encoded: String) -> Result<(), ServerError> {
    tokio::task::spawn_blocking(move || {
        let hash = PasswordHash::new(&encoded).map_err(|_| ServerError::Unavailable)?;
        Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .map_err(|_| ServerError::Forbidden)
    })
    .await
    .map_err(|_| ServerError::Unavailable)?
}
#[cfg(test)]
mod tests;
