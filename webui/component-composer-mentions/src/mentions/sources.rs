use gatehouse_webui_api::Client;
use gatehouse_wire::{
    ActorId, FilesystemEntry, FilesystemOperation, FilesystemResponse, SessionId,
};

pub(super) async fn list_files(
    client: &Client,
    actor: ActorId,
    id: SessionId,
    directory: String,
    after: Option<String>,
) -> Result<(Vec<FilesystemEntry>, Option<String>), String> {
    match mochiba_webui_provider_workbench::fs::request(
        client,
        actor,
        id,
        directory,
        FilesystemOperation::List { after, limit: 128 },
    )
    .await?
    {
        FilesystemResponse::List { entries, next } => Ok((entries, next)),
        _ => Err("Unexpected workspace directory response.".into()),
    }
}
