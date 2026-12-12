use gatehouse_wire::{GitCredentialValue, ProfileId};
use mochiba_state::{Gatehouse, Principal};
use orch_workspace_git::{CredentialSource, GitCredentials, GitError, Repository};

pub(super) struct Credentials<'a> {
    pub server: &'a Gatehouse,
    pub actor: &'a Principal,
    pub profile: ProfileId,
    pub id: Option<&'a str>,
    pub push_username: Option<&'a str>,
}

#[async_trait::async_trait]
impl CredentialSource for Credentials<'_> {
    async fn resolve(&self, repository: &Repository) -> Result<GitCredentials, GitError> {
        let Some(id) = self.id else {
            if let Some(conn) = self.server.forges.connection(
                self.actor.actor_id,
                self.profile,
                repository.as_str(),
            ) && let Some((username, token)) = conn
                .static_https_credentials()
                .map_err(|_| GitError::CredentialDenied)?
            {
                return Ok(GitCredentials::HttpsToken { username, token });
            }
            return Ok(GitCredentials::Anonymous);
        };
        let vault = self
            .server
            .vault()
            .map_err(|_| GitError::CredentialDenied)?;
        let access = gatehouse_vault::Access {
            actor_id: self.actor.actor_id,
            is_admin: self.actor.is_admin,
        };
        let record = vault
            .get_usable(access, id)
            .await
            .map_err(|_| GitError::CredentialDenied)?;
        if record.metadata.git.is_some() {
            let secret = vault
                .resolve_git(access, id, repository.as_str(), self.profile)
                .await
                .map_err(|_| GitError::CredentialDenied)?;
            match serde_json::from_str::<GitCredentialValue>(secret.expose_secret())
                .map_err(|_| GitError::CredentialDenied)?
            {
                GitCredentialValue::HttpsToken { username, token } => {
                    Ok(GitCredentials::HttpsToken {
                        username: username.into(),
                        token: token.into(),
                    })
                }
                GitCredentialValue::SshKey { private_key } => Ok(GitCredentials::SshKey {
                    private_key: private_key.into(),
                }),
            }
        } else {
            let (username, token) = vault
                .resolve_forge_push(
                    access,
                    id,
                    repository.as_str(),
                    self.profile,
                    self.push_username,
                )
                .await
                .map_err(|_| GitError::CredentialDenied)?;
            Ok(GitCredentials::HttpsToken { username, token })
        }
    }
}
