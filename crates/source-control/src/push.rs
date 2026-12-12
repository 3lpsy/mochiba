use crate::GitAccess as _;
use base64::Engine;
use gatehouse_wire::{
    FilesystemOperation, FilesystemRequest, FilesystemResponse, ForgePermission, GitOperation,
    GitResult, RequestId, SessionId,
};
use mochiba_conversations::ConversationArchive as _;
use mochiba_sessions::SessionAdmission as _;
use mochiba_state::{Gatehouse, Principal, ServerError};
use mochiba_workspaces::WorkspaceBindings as _;
use orch_control::FilesystemOutcome;
use tokio::io::AsyncWriteExt;
use url::Url;

const MAX: u64 = 64 * 1024 * 1024;
const CHUNK: u64 = 192 * 1024;

pub(super) async fn publish_git(
    server: &Gatehouse,
    actor: &Principal,
    session: SessionId,
    branch: &str,
    head: &str,
) -> Result<(), ServerError> {
    let _permit = server
        .git_push_slots
        .try_acquire()
        .map_err(|_| ServerError::Unavailable)?;
    let tmp = export_session_bundle(server, actor, session, head, true).await?;
    let conn = server
        .forge_connection(actor, session, true)
        .await?
        .ok_or(ServerError::Forbidden)?;
    if !conn.permissions.contains(&ForgePermission::Push) {
        return Err(ServerError::Forbidden);
    }
    let record = server.session(actor, &session.to_string()).await?.value;
    server
        .ensure_session_workspace_runtime_access(actor, &record)
        .await?;
    let parsed_url = Url::parse(&conn.repository).map_err(|_| ServerError::Invalid)?;
    let pinned_addrs =
        mochiba_forge::ssrf::resolve_and_validate_addrs(&parsed_url, &server.git_outbound_policy)
            .await
            .map_err(|error| crate::forge_error(&error))?;
    let token = conn
        .push_token()
        .map_err(|error| crate::forge_error(&error))?;
    let repository = orch_workspace_git::Repository::parse(&conn.repository)
        .map_err(|_| ServerError::Invalid)?;
    let username = conn
        .push_username
        .clone()
        .ok_or(ServerError::Forbidden)?
        .into();
    orch_workspace_git::push_bundle_with_options(
        tmp.path(),
        &repository,
        branch,
        head,
        orch_workspace_git::GitCredentials::HttpsToken { username, token },
        orch_workspace_git::PushOptions {
            ca_pem: server.git_outbound_policy.extra_ca_pem.clone(),
            pinned_addrs: Some(pinned_addrs),
        },
    )
    .await
    .map_err(|_| ServerError::Conflict)
}

/// Streams a bounded 64 MiB bundle from the worker into a temp file and scrubs chunk receipts.
pub(super) async fn export_session_bundle(
    server: &Gatehouse,
    actor: &Principal,
    session: SessionId,
    head: &str,
    require_connection: bool,
) -> Result<tempfile::NamedTempFile, ServerError> {
    let tmp = tempfile::NamedTempFile::new().map_err(|_| ServerError::Unavailable)?;
    let mut file = tokio::fs::File::from_std(tmp.reopen().map_err(|_| ServerError::Unavailable)?);
    let mut offset = 0;
    let mut size = None;
    loop {
        if require_connection {
            let connection = server
                .forge_connection(actor, session, true)
                .await?
                .ok_or(ServerError::Forbidden)?;
            if !connection.permissions.contains(&ForgePermission::Push) {
                return Err(ServerError::Forbidden);
            }
        }
        let request = FilesystemRequest {
            request_id: RequestId::new(),
            actor_id: actor.actor_id,
            session_id: session,
            root_id: "workspace".into(),
            path: String::new(),
            operation: FilesystemOperation::Git {
                operation: GitOperation::Export {
                    head: head.to_owned(),
                    offset,
                },
            },
        };
        let id = request.request_id.to_string();
        let result = server.archive_operation(actor, request).await?;
        let FilesystemOutcome::Success {
            response:
                FilesystemResponse::Git {
                    result: GitResult::Export { data, total },
                },
        } = result
        else {
            return Err(ServerError::Conflict);
        };
        forget_git_chunk(server, &id).await?;
        if total > MAX || total <= offset || size.is_some_and(|s| s != total) {
            return Err(ServerError::Invalid);
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| ServerError::Invalid)?;
        if bytes.len() as u64 != (total - offset).min(CHUNK) {
            return Err(ServerError::Invalid);
        }
        file.write_all(&bytes)
            .await
            .map_err(|_| ServerError::Unavailable)?;
        offset += bytes.len() as u64;
        size = Some(total);
        if offset == total {
            break;
        }
    }
    file.flush().await.map_err(|_| ServerError::Unavailable)?;
    Ok(tmp)
}

async fn forget_git_chunk(server: &Gatehouse, id: &str) -> Result<(), ServerError> {
    let _lock = server.mutation.lock().await;
    let (doc, mut record): (_, mochiba_filesystem::FilesystemRecord) =
        server.document("filesystem_requests", id).await?;
    let response = record.outcome.take().ok_or(ServerError::Conflict)?;
    let hash = mochiba_state::service::digest(
        &serde_json::to_vec(&response).map_err(|_| ServerError::Unavailable)?,
    );
    record.outcome = Some(FilesystemOutcome::Failed {
        reason: orch_control::FilesystemFailure::Expired,
    });
    server
        .store
        .apply(vec![
            mochiba_state::service::change("filesystem_requests", id, Some(doc.revision), &record)?,
            mochiba_state::service::change("git_chunk_receipts", id, None, &hash)?,
        ])
        .await?;
    Ok(())
}
