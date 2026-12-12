use gatehouse_wire::{RequestId, SessionAttachment};

use crate::{
    AttachmentUploadState, DraftAttachment, begin_draft_attachment_upload,
    finish_draft_attachment_upload, push_draft_attachment, update_draft_attachment_progress,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadState {
    Selected,
    Uploading { attempt: RequestId },
    Ready { attachment_id: String },
    Failed { message: String },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftImage {
    pub id: RequestId,
    pub name: String,
    pub mime: String,
    pub byte_length: u64,
    pub state: UploadState,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub text: String,
    pub images: Vec<DraftImage>,
    pub attachments: Vec<DraftAttachment>,
    pending: Option<Submission>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submission {
    pub id: RequestId,
    pub text: String,
    pub attachment_ids: Vec<String>,
    pub session_attachment_ids: Vec<RequestId>,
    images: Vec<DraftImage>,
    attachments: Vec<DraftAttachment>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DraftError {
    #[error("Wait for the pending send.")]
    Sending,
    #[error("Add a message or image first.")]
    Empty,
    #[error("Finish uploading images before sending.")]
    UploadPending,
    #[error("This model does not accept images.")]
    UnsupportedImages,
    #[error("The draft or image exceeds its limits.")]
    Invalid,
    #[error("The image or send request is no longer current.")]
    Stale,
}
impl Draft {
    pub fn is_sending(&self) -> bool {
        self.pending.is_some()
    }
    pub fn add_image(&mut self, image: DraftImage) -> Result<(), DraftError> {
        if self.images.len() >= gatehouse_wire::MAX_ATTACHMENTS
            || self.images.iter().any(|other| other.id == image.id)
            || !matches!(
                image.mime.as_str(),
                "image/png" | "image/jpeg" | "image/webp"
            )
            || image.byte_length == 0
            || image.byte_length > 10 * 1024 * 1024
            || image.name.is_empty()
            || image.name.len() > 255
        {
            return Err(DraftError::Invalid);
        }
        self.images.push(image);
        Ok(())
    }
    pub fn remove_image(&mut self, id: RequestId) {
        self.images.retain(|image| image.id != id);
    }
    pub fn begin_upload(&mut self, id: RequestId, attempt: RequestId) -> Result<(), DraftError> {
        let image = self
            .images
            .iter_mut()
            .find(|image| image.id == id)
            .ok_or(DraftError::Stale)?;
        image.state = UploadState::Uploading { attempt };
        Ok(())
    }
    pub fn finish_upload(
        &mut self,
        id: RequestId,
        attempt: RequestId,
        result: Result<String, String>,
    ) -> Result<(), DraftError> {
        let image = self
            .images
            .iter_mut()
            .find(|image| image.id == id)
            .ok_or(DraftError::Stale)?;
        if image.state != (UploadState::Uploading { attempt }) {
            return Err(DraftError::Stale);
        }
        image.state = match result {
            Ok(attachment_id) if !attachment_id.is_empty() && attachment_id.len() <= 128 => {
                UploadState::Ready { attachment_id }
            }
            Ok(_) => return Err(DraftError::Invalid),
            Err(message) => UploadState::Failed {
                message: message.chars().take(256).collect(),
            },
        };
        Ok(())
    }
    pub fn add_attachment(&mut self, item: DraftAttachment) -> Result<(), DraftError> {
        push_draft_attachment(&mut self.attachments, item)
    }
    pub fn remove_attachment(&mut self, id: RequestId) {
        self.attachments.retain(|item| item.id != id);
    }
    pub fn begin_attachment_upload(
        &mut self,
        id: RequestId,
        attempt: RequestId,
    ) -> Result<(), DraftError> {
        begin_draft_attachment_upload(&mut self.attachments, id, attempt)
    }
    pub fn update_attachment_progress(
        &mut self,
        id: RequestId,
        attempt: RequestId,
        sent: u64,
        total: u64,
    ) -> Result<(), DraftError> {
        update_draft_attachment_progress(&mut self.attachments, id, attempt, sent, total)
    }
    pub fn finish_attachment_upload(
        &mut self,
        id: RequestId,
        attempt: RequestId,
        result: Result<SessionAttachment, String>,
    ) -> Result<(), DraftError> {
        finish_draft_attachment_upload(&mut self.attachments, id, attempt, result)
    }
    pub fn begin_send(
        &mut self,
        id: RequestId,
        supports_images: bool,
    ) -> Result<Submission, DraftError> {
        if self.pending.is_some() {
            return Err(DraftError::Sending);
        }
        if self.text.trim().is_empty() && self.images.is_empty() && self.attachments.is_empty() {
            return Err(DraftError::Empty);
        }
        if self.text.len() > 1_048_576 {
            return Err(DraftError::Invalid);
        }
        if !self.images.is_empty() && !supports_images {
            return Err(DraftError::UnsupportedImages);
        }
        let attachment_ids = self
            .images
            .iter()
            .map(|image| match &image.state {
                UploadState::Ready { attachment_id } => Ok(attachment_id.clone()),
                _ => Err(DraftError::UploadPending),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let session_attachment_ids = self
            .attachments
            .iter()
            .map(|item| match &item.state {
                AttachmentUploadState::Ready { meta } => Ok(meta.attachment_id),
                _ => Err(DraftError::UploadPending),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let submission = Submission {
            id,
            text: self.text.clone(),
            attachment_ids,
            session_attachment_ids,
            images: self.images.clone(),
            attachments: self.attachments.clone(),
        };
        self.pending = Some(submission.clone());
        Ok(submission)
    }
    /// A failed send retains the draft; acknowledgement preserves edits made in flight.
    pub fn finish_send(&mut self, id: RequestId, is_success: bool) -> Result<(), DraftError> {
        let pending = self
            .pending
            .as_ref()
            .filter(|pending| pending.id == id)
            .ok_or(DraftError::Stale)?;
        if is_success {
            if self.text == pending.text {
                self.text.clear();
            }
            self.images.retain(|image| !pending.images.contains(image));
            self.attachments
                .retain(|item| !pending.attachments.contains(item));
        }
        self.pending = None;
        Ok(())
    }
}
