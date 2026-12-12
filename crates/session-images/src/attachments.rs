use gatehouse_wire::{ActorId, ImageAttachment, SessionId};
use mochiba_state::{Gatehouse, Principal, ServerError};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
struct StoredImage {
    owner_id: ActorId,
    session_id: SessionId,
    image: ImageAttachment,
}
pub trait Images {
    fn ensure_images(
        &self,
        actor: &Principal,
        session: SessionId,
        images: &[ImageAttachment],
    ) -> impl std::future::Future<Output = Result<(), ServerError>> + Send;
    fn ensure_image_access(
        &self,
        actor: &Principal,
        id: SessionId,
    ) -> impl std::future::Future<Output = Result<(), ServerError>> + Send;
    fn upload_image(
        &self,
        actor: &Principal,
        session: SessionId,
        image: ImageAttachment,
    ) -> impl std::future::Future<Output = Result<(), ServerError>> + Send;
    fn session_image(
        &self,
        actor: &Principal,
        session: SessionId,
        id: gatehouse_wire::RequestId,
    ) -> impl std::future::Future<Output = Result<ImageAttachment, ServerError>> + Send;
}

impl Images for Gatehouse {
    async fn ensure_images(
        &self,
        actor: &Principal,
        session: SessionId,
        images: &[ImageAttachment],
    ) -> Result<(), ServerError> {
        for image in images {
            let (_, stored): (_, StoredImage) = self
                .document("images", &format!("{session}-{}", image.image_id))
                .await?;
            if stored.owner_id != actor.actor_id
                || stored.session_id != session
                || stored.image != *image
            {
                return Err(ServerError::Forbidden);
            }
        }
        Ok(())
    }

    async fn ensure_image_access(
        &self,
        actor: &Principal,
        id: SessionId,
    ) -> Result<(), ServerError> {
        let (_, session): (_, mochiba_state::SessionRecord) =
            self.document("sessions", &id.to_string()).await?;
        let (_, profile): (_, mochiba_state::Profile) = self
            .document("profiles", &session.start.request.profile_id.to_string())
            .await?;
        let action = gatehouse_wire::SessionAction::SendInput;
        if actor.actor_id != session.owner_id
            || !actor.is_profile_allowed(profile.id)
            || !actor.is_target_allowed(&session.start.request.execution)
            || !profile.enabled
            || !profile.allowed_actions.contains(&action)
            || !session.start.request.allowed_actions.contains(&action)
        {
            return Err(ServerError::Forbidden);
        }
        Ok(())
    }
    async fn upload_image(
        &self,
        actor: &Principal,
        session: SessionId,
        image: ImageAttachment,
    ) -> Result<(), ServerError> {
        use gatehouse_wire::EnsureValid as _;
        image.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let _guard = self.mutation.lock().await;
        self.ensure_image_access(actor, session).await?;
        validate_raster(&image)?;
        let key = format!("{session}-{}", image.image_id);
        if self.store.get("images", &key).await?.is_some() {
            return self.ensure_images(actor, session, &[image]).await;
        }
        let counter = self.store.get("image_counts", &session.to_string()).await?;
        let count = match &counter {
            Some(counter) => counter.value.as_u64().ok_or(ServerError::Unavailable)?,
            None => 0,
        };
        if count >= 64 {
            return Err(ServerError::Conflict);
        }
        let stored = StoredImage {
            owner_id: actor.actor_id,
            session_id: session,
            image,
        };
        self.store
            .apply(vec![
                mochiba_state::service::change("images", &key, None, &stored)?,
                mochiba_state::service::change(
                    "image_counts",
                    &session.to_string(),
                    counter.map(|row| row.revision),
                    &(count + 1),
                )?,
            ])
            .await?;
        Ok(())
    }
    async fn session_image(
        &self,
        actor: &Principal,
        session: SessionId,
        id: gatehouse_wire::RequestId,
    ) -> Result<ImageAttachment, ServerError> {
        self.ensure_image_access(actor, session).await?;
        let (_, stored): (_, StoredImage) =
            self.document("images", &format!("{session}-{id}")).await?;
        if stored.owner_id != actor.actor_id || stored.session_id != session {
            return Err(ServerError::Forbidden);
        }
        Ok(stored.image)
    }
}

fn validate_raster(attachment: &ImageAttachment) -> Result<(), ServerError> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let bytes = STANDARD
        .decode(&attachment.data_base64)
        .map_err(|_| ServerError::Invalid)?;
    let format = image::guess_format(&bytes).map_err(|_| ServerError::Invalid)?;
    let mime = match format {
        image::ImageFormat::Png => "image/png",
        image::ImageFormat::Jpeg => "image/jpeg",
        image::ImageFormat::WebP => "image/webp",
        _ => return Err(ServerError::Invalid),
    };
    if mime != attachment.media_type {
        return Err(ServerError::Invalid);
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(|_| ServerError::Invalid)?;
    Ok(())
}
