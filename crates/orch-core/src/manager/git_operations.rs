use crate::{CoreError, session::ManagedSession};
use gatehouse_wire::{FilesystemRequest, FilesystemResponse};
pub(super) async fn execute(
    session: &ManagedSession,
    request: &FilesystemRequest,
) -> Result<FilesystemResponse, CoreError> {
    if !matches!(
        session.terminal_context.ensure_identity()?,
        orch_runtime::RuntimeIdentity::Current
    ) {
        return Err(orch_filesystem::FilesystemError::Unsupported.into());
    }
    let Some(placement) = orch_git::Placement::resolve(
        &session.terminal_context.workspace,
        session.git_pool.as_deref(),
    )
    .map_err(|_| orch_filesystem::FilesystemError::Unavailable)?
    else {
        return if matches!(
            request.operation,
            gatehouse_wire::FilesystemOperation::Changes
        ) {
            Ok(FilesystemResponse::ChangedFiles {
                is_repository: false,
                branch: None,
                files: vec![],
                is_truncated: false,
            })
        } else {
            Err(orch_filesystem::FilesystemError::Unsupported.into())
        };
    };
    placement.run(async {
                if let gatehouse_wire::FilesystemOperation::Git{operation:gatehouse_wire::GitOperation::Export{head,offset}}=&request.operation{
                    let mut export = session.git_export.lock().await;
                    return orch_git::Export::chunk(&mut export,&session.terminal_context.workspace,head,*offset).await.map(|result|FilesystemResponse::Git{result}).map_err(|_|orch_filesystem::FilesystemError::Unavailable.into());
                }
                orch_git::execute(&session.terminal_context.workspace,request).await.map_err(|error|{
                    tracing::warn!(session_id=%request.session_id,error=%error,"workspace Git operation failed");
                    orch_filesystem::FilesystemError::Unavailable.into()
                })
            }).await
}
