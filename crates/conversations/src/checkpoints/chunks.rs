use crate::checkpoints::records::checkpoint_origin;
use gatehouse_conversation::HistoryEntry;
use gatehouse_wire::SessionId;
use mochiba_state::{Gatehouse, ServerError, service::digest};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct HistoryChunk {
    last: u64,
    id: String,
}

pub(super) async fn store_checkpoint_history(
    server: &Gatehouse,
    entries: &[HistoryEntry],
) -> Result<Vec<HistoryChunk>, ServerError> {
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < entries.len() {
        let mut end = start;
        let mut bytes = 2;
        while end < entries.len() && end - start < 64 {
            let size = serde_json::to_vec(&entries[end])
                .map_err(|_| ServerError::Invalid)?
                .len()
                + 1;
            if end > start && bytes + size > 256 * 1024 {
                break;
            }
            bytes += size;
            end += 1;
        }
        let chunk = &entries[start..end];
        let id = digest(&serde_json::to_vec(chunk).map_err(|_| ServerError::Invalid)?);
        if server
            .store
            .get("checkpoint_history_blocks", &id)
            .await?
            .is_none()
        {
            match server
                .save("checkpoint_history_blocks", &id, None, &chunk)
                .await
            {
                Ok(()) | Err(ServerError::Conflict) => {}
                Err(error) => return Err(error),
            }
        }
        chunks.push(HistoryChunk {
            last: chunk.last().ok_or(ServerError::Invalid)?.cursor,
            id,
        });
        start = end;
    }
    Ok(chunks)
}

pub(crate) async fn inherited_checkpoint_rows(
    server: &Gatehouse,
    session: SessionId,
    after: u64,
    limit: usize,
) -> Result<Vec<HistoryEntry>, ServerError> {
    let Some(origin) = checkpoint_origin(server, session).await? else {
        return Ok(Vec::new());
    };
    let mut result = Vec::new();
    for chunk in origin.chunks.iter().skip_while(|item| item.last <= after) {
        let (_, rows): (_, Vec<HistoryEntry>) = server
            .document("checkpoint_history_blocks", &chunk.id)
            .await?;
        result.extend(
            rows.into_iter()
                .filter(|entry| entry.cursor > after)
                .take(limit - result.len()),
        );
        if result.len() == limit {
            break;
        }
    }
    Ok(result)
}
