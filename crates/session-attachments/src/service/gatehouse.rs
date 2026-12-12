//! `SessionAttachments` implementation for `Gatehouse`.

use bytes::Bytes;
use futures_util::Stream;
use gatehouse_store::Change;
use gatehouse_wire::{ImageAttachment, RequestId, SessionAttachment, SessionId};
use mochiba_state::{Gatehouse, Principal, ServerError, SessionRecord};
use std::time::Duration;

use super::preview::load_preview_inner;
use super::spec::{KIND_ATTACHMENTS, SessionAttachments, StoredAttachment};
use crate::lifecycle::SweepStats;

impl SessionAttachments for Gatehouse {
    async fn ensure_attachment_write_access(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> Result<SessionRecord, ServerError> {
        crate::access::ensure_write_access(self, actor, session).await
    }

    async fn ensure_attachment_read_access(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> Result<SessionRecord, ServerError> {
        crate::access::ensure_read_access(self, actor, session).await
    }

    async fn upload_attachment_stream<S, E>(
        &self,
        actor: &Principal,
        session: SessionId,
        filename: String,
        attachment_id: Option<RequestId>,
        expected_sha256: Option<String>,
        stream: S,
    ) -> Result<SessionAttachment, ServerError>
    where
        S: Stream<Item = Result<Bytes, E>> + Send + Unpin,
        E: Send,
    {
        crate::upload::upload_stream(
            self,
            actor,
            session,
            filename,
            attachment_id,
            expected_sha256,
            stream,
        )
        .await
    }

    async fn get_attachment_meta(
        &self,
        actor: &Principal,
        session: SessionId,
        attachment_id: RequestId,
    ) -> Result<SessionAttachment, ServerError> {
        self.ensure_attachment_read_access(actor, session).await?;
        let (_, stored): (_, StoredAttachment) = self
            .document(KIND_ATTACHMENTS, &format!("{session}-{attachment_id}"))
            .await?;
        if stored.owner_id != actor.actor_id || stored.attachment.session_id != session {
            return Err(ServerError::Forbidden);
        }
        Ok(stored.attachment)
    }

    async fn list_session_attachments(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> Result<Vec<SessionAttachment>, ServerError> {
        crate::access::list_session_attachments(self, actor, session).await
    }

    async fn open_attachment_blob(
        &self,
        actor: &Principal,
        session: SessionId,
        attachment_id: RequestId,
    ) -> Result<(SessionAttachment, tokio::fs::File, u64), ServerError> {
        let meta = self
            .get_attachment_meta(actor, session, attachment_id)
            .await?;
        let (file, size) = self
            .attachments()?
            .open_blob(session, attachment_id)
            .await?;
        Ok((meta, file, size))
    }

    async fn load_preview_image(
        &self,
        actor: &Principal,
        session: SessionId,
        attachment_id: RequestId,
    ) -> Result<Option<ImageAttachment>, ServerError> {
        self.ensure_attachment_read_access(actor, session).await?;
        load_preview_inner(self, actor, session, attachment_id).await
    }

    async fn ensure_preview_image(
        &self,
        actor: &Principal,
        session: SessionId,
        image: &ImageAttachment,
    ) -> Result<(), ServerError> {
        let expected = load_preview_inner(self, actor, session, image.image_id)
            .await?
            .ok_or(ServerError::Forbidden)?;
        if expected != *image {
            return Err(ServerError::Forbidden);
        }
        Ok(())
    }

    async fn mark_attachments_referenced_changes(
        &self,
        actor: &Principal,
        session: SessionId,
        ids: &[RequestId],
    ) -> Result<Vec<Change>, ServerError> {
        crate::access::mark_referenced_changes(self, actor, session, ids).await
    }

    async fn delete_unreferenced_attachment(
        &self,
        actor: &Principal,
        session: SessionId,
        attachment_id: RequestId,
    ) -> Result<(), ServerError> {
        crate::access::delete_unreferenced(self, actor, session, attachment_id).await
    }

    async fn read_attachment_chunk_for_machine(
        &self,
        machine_id: &str,
        session: SessionId,
        attachment_id: RequestId,
        offset: u64,
        max_len: usize,
    ) -> Result<(Vec<u8>, u64), ServerError> {
        crate::access::read_chunk_for_machine(
            self,
            machine_id,
            session,
            attachment_id,
            offset,
            max_len,
        )
        .await
    }

    async fn purge_session_attachments(&self, session: SessionId) -> Result<usize, ServerError> {
        crate::lifecycle::purge_session(self, session).await
    }

    async fn sweep_attachments(
        &self,
        temp_ttl: Duration,
        draft_ttl: Duration,
    ) -> Result<SweepStats, ServerError> {
        crate::lifecycle::sweep(self, temp_ttl, draft_ttl).await
    }
}
