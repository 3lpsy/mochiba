//! Session attachment trait contract and stored document metadata models.

use bytes::Bytes;
use futures_util::Stream;
use gatehouse_store::Change;
use gatehouse_wire::{ActorId, ImageAttachment, RequestId, SessionAttachment, SessionId};
use mochiba_state::{Principal, ServerError, SessionRecord};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::time::Duration;

use crate::lifecycle::SweepStats;

pub const MAX_SESSION_ATTACHMENTS: u64 = 500;
pub const MAX_SESSION_ATTACHMENT_BYTES: u64 = 512 * 1024 * 1024;
pub(crate) const KIND_ATTACHMENTS: &str = "session_attachments";
pub(crate) const KIND_COUNTS: &str = "attachment_counts";

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct StoredAttachment {
    pub owner_id: ActorId,
    pub attachment: SessionAttachment,
    #[serde(default)]
    pub preview_media_type: Option<String>,
    #[serde(default)]
    pub is_referenced: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct AttachmentQuota {
    pub count: u64,
    pub total_bytes: u64,
}

pub trait SessionAttachments {
    fn ensure_attachment_write_access(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> impl Future<Output = Result<SessionRecord, ServerError>> + Send;

    fn ensure_attachment_read_access(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> impl Future<Output = Result<SessionRecord, ServerError>> + Send;

    fn upload_attachment_stream<S, E>(
        &self,
        actor: &Principal,
        session: SessionId,
        filename: String,
        attachment_id: Option<RequestId>,
        expected_sha256: Option<String>,
        stream: S,
    ) -> impl Future<Output = Result<SessionAttachment, ServerError>> + Send
    where
        S: Stream<Item = Result<Bytes, E>> + Send + Unpin,
        E: Send;

    fn get_attachment_meta(
        &self,
        actor: &Principal,
        session: SessionId,
        attachment_id: RequestId,
    ) -> impl Future<Output = Result<SessionAttachment, ServerError>> + Send;

    fn list_session_attachments(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> impl Future<Output = Result<Vec<SessionAttachment>, ServerError>> + Send;

    fn open_attachment_blob(
        &self,
        actor: &Principal,
        session: SessionId,
        attachment_id: RequestId,
    ) -> impl Future<Output = Result<(SessionAttachment, tokio::fs::File, u64), ServerError>> + Send;

    fn load_preview_image(
        &self,
        actor: &Principal,
        session: SessionId,
        attachment_id: RequestId,
    ) -> impl Future<Output = Result<Option<ImageAttachment>, ServerError>> + Send;

    fn ensure_preview_image(
        &self,
        actor: &Principal,
        session: SessionId,
        image: &ImageAttachment,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;

    fn mark_attachments_referenced_changes(
        &self,
        actor: &Principal,
        session: SessionId,
        ids: &[RequestId],
    ) -> impl Future<Output = Result<Vec<Change>, ServerError>> + Send;

    fn delete_unreferenced_attachment(
        &self,
        actor: &Principal,
        session: SessionId,
        attachment_id: RequestId,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;

    fn read_attachment_chunk_for_machine(
        &self,
        machine_id: &str,
        session: SessionId,
        attachment_id: RequestId,
        offset: u64,
        max_len: usize,
    ) -> impl Future<Output = Result<(Vec<u8>, u64), ServerError>> + Send;

    fn purge_session_attachments(
        &self,
        session: SessionId,
    ) -> impl Future<Output = Result<usize, ServerError>> + Send;

    fn sweep_attachments(
        &self,
        temp_ttl: Duration,
        draft_ttl: Duration,
    ) -> impl Future<Output = Result<SweepStats, ServerError>> + Send;
}
