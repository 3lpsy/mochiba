//! Delegates workspace file opening to the shared 1 MiB chunked reader in `provider-workbench`.

use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, SessionId};
use mochiba_webui_provider_workbench::Document;

pub(super) use mochiba_webui_provider_workbench::fs::{
    MAX_EDITABLE_TEXT_BYTES, SINGLE_SHOT_MAX_BYTES,
};

/// Opens a workspace file via streaming URL for media/large files or full UTF-8 read up to 1 MiB.
pub(crate) async fn open_workspace_file(
    client: &Client,
    actor: ActorId,
    session: SessionId,
    path: String,
    known_size: Option<u64>,
    can_write: bool,
) -> Result<Document, String> {
    mochiba_webui_provider_workbench::fs::open_workspace_file(
        client, actor, session, path, known_size, can_write,
    )
    .await
}
