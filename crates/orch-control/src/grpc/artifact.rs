use super::{GrpcConnector, client::client, messages};
use crate::ControlError;
use gatehouse_wire::{EnsureValid, WORKSPACE_ARTIFACT_CHUNK_BYTES, WorkspaceGitArtifact};
use orch_workspace_git::{GitError, Limits, Manifest, Snapshot};
use std::{io::Write, path::Path};
use tonic::Request;
use tonic_prost::ProstCodec;

impl GrpcConnector {
    pub async fn download_artifact(
        &self,
        descriptor: &WorkspaceGitArtifact,
        root: &Path,
        limits: &Limits,
    ) -> Result<Snapshot, GitError> {
        descriptor
            .ensure_valid()
            .map_err(|_| GitError::SnapshotMismatch)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| GitError::Limit)?
            .as_secs();
        let remaining = descriptor
            .expires_at_unix_seconds
            .checked_sub(now)
            .filter(|n| *n > 0 && *n <= 300)
            .ok_or(GitError::Limit)?;
        if descriptor.manifest.bundle_bytes > limits.max_bundle_bytes
            || descriptor.manifest.checkout_bytes > limits.max_checkout_bytes
            || descriptor.manifest.file_count > limits.max_files
        {
            return Err(GitError::Limit);
        }
        tokio::time::timeout(
            limits
                .timeout
                .min(std::time::Duration::from_secs(remaining)),
            self.download_inner(descriptor, root, limits),
        )
        .await
        .map_err(|_| GitError::Limit)?
    }
    async fn download_inner(
        &self,
        descriptor: &WorkspaceGitArtifact,
        root: &Path,
        limits: &Limits,
    ) -> Result<Snapshot, GitError> {
        let channel = self
            .tls
            .endpoint()
            .map_err(|_| GitError::CredentialDenied)?
            .timeout(std::time::Duration::from_secs(30))
            .connect()
            .await
            .map_err(|_| GitError::CredentialDenied)?;
        let mut client =
            client(channel).max_decoding_message_size(WORKSPACE_ARTIFACT_CHUNK_BYTES + 64);
        let root = orch_workspace_git::ensure_private_cache(root)?;
        let mut file = tempfile::NamedTempFile::new_in(&root)?;
        let mut offset = 0;
        while offset < descriptor.manifest.bundle_bytes {
            let response = chunk(&mut client, descriptor, offset)
                .await
                .map_err(|_| GitError::CredentialDenied)?;
            let expected = usize::try_from(
                (descriptor.manifest.bundle_bytes - offset)
                    .min(WORKSPACE_ARTIFACT_CHUNK_BYTES as u64),
            )
            .map_err(|_| GitError::Limit)?;
            if response.offset != offset || response.chunk.len() != expected {
                return Err(GitError::SnapshotMismatch);
            }
            file.write_all(&response.chunk)?;
            offset += response.chunk.len() as u64;
        }
        file.flush()?;
        let m = &descriptor.manifest;
        let manifest = Manifest {
            repository: m.repository.clone(),
            commit: m.commit.clone(),
            sha256: m.sha256.clone(),
            bundle_bytes: m.bundle_bytes,
            file_count: m.file_count,
            checkout_bytes: m.checkout_bytes,
        };
        orch_workspace_git::import_snapshot(&root, &manifest, file.path(), limits).await
    }
}
async fn chunk(
    client: &mut super::client::GatewayGrpc,
    descriptor: &WorkspaceGitArtifact,
    offset: u64,
) -> Result<messages::WorkspaceArtifactResponse, ControlError> {
    client
        .ready()
        .await
        .map_err(|_| ControlError::Unavailable)?;
    let response: tonic::Response<messages::WorkspaceArtifactResponse> =
        gatehouse_trace_context::operation_result(
            gatehouse_trace_context::Operation::GatewayCall,
            client.unary(
                Request::new(messages::WorkspaceArtifactRequest {
                    descriptor_json: serde_json::to_vec(descriptor)
                        .map_err(|_| ControlError::Invalid)?,
                    offset,
                }),
                "/gatehouse.orchestrator.v1.OrchestratorGateway/WorkspaceArtifact"
                    .parse()
                    .map_err(|_| ControlError::Invalid)?,
                ProstCodec::default(),
            ),
        )
        .await
        .map_err(|status| super::client::status_error(&status))?;
    Ok(response.into_inner())
}
