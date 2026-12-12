use super::{GrpcConnector, client::client, messages};
use gatehouse_wire::{EnsureValid, GitCredentialValue, WorkspaceBinding};
use orch_workspace_git::{GitCredentials, GitError};
use tonic::Request;
use tonic_prost::ProstCodec;

impl GrpcConnector {
    pub async fn workspace_git_credentials(
        &self,
        binding: &WorkspaceBinding,
    ) -> Result<GitCredentials, GitError> {
        binding
            .ensure_valid()
            .map_err(|_| GitError::CredentialDenied)?;
        let credential = binding
            .git
            .as_ref()
            .and_then(|source| source.credential.as_ref())
            .ok_or(GitError::CredentialDenied)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| GitError::CredentialDenied)?
            .as_secs();
        if credential.expires_at_unix_seconds <= now
            || credential.expires_at_unix_seconds - now > 300
        {
            return Err(GitError::CredentialDenied);
        }
        let channel = self
            .tls
            .endpoint()
            .map_err(|_| GitError::CredentialDenied)?
            .timeout(std::time::Duration::from_secs(30))
            .connect()
            .await
            .map_err(|_| GitError::CredentialDenied)?;
        let mut client = client(channel).max_decoding_message_size(65_600);
        client
            .ready()
            .await
            .map_err(|_| GitError::CredentialDenied)?;
        let response: tonic::Response<messages::RedeemResponse> =
            gatehouse_trace_context::operation_result(
                gatehouse_trace_context::Operation::GatewayCall,
                client.unary(
                    Request::new(messages::WorkspaceGitCredentialRequest {
                        binding_json: serde_json::to_vec(binding)
                            .map_err(|_| GitError::CredentialDenied)?,
                        connection_id: credential.connection_id.to_string(),
                    }),
                    "/gatehouse.orchestrator.v1.OrchestratorGateway/WorkspaceGitCredential"
                        .parse()
                        .map_err(|_| GitError::CredentialDenied)?,
                    ProstCodec::default(),
                ),
            )
            .await
            .map_err(|_| GitError::CredentialDenied)?;
        let mut response = response.into_inner();
        let secret = zeroize::Zeroizing::new(std::mem::take(&mut response.secret_utf8));
        if secret.is_empty() || secret.len() > 65_536 {
            return Err(GitError::CredentialDenied);
        }
        match serde_json::from_slice::<GitCredentialValue>(&secret)
            .map_err(|_| GitError::CredentialDenied)?
        {
            GitCredentialValue::HttpsToken { username, token } => Ok(GitCredentials::HttpsToken {
                username: username.into(),
                token: token.into(),
            }),
            GitCredentialValue::SshKey { private_key } => Ok(GitCredentials::SshKey {
                private_key: private_key.into(),
            }),
        }
    }
}
