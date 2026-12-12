use axum::{
    Json,
    extract::{Path, State},
    http::header,
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gatehouse_wire::{
    CommandEnvelope, CommandId, HarnessCommand, ImageAttachment, RequestId, SessionId, TurnId,
};
use mochiba_extractors::Actor;
use mochiba_session_commands::SessionCommands;
use mochiba_session_images::Images;
use mochiba_state::{Gatehouse, ServerError};
use serde::Deserialize;

use crate::message_attachments::{ResolveRequest, resolve_message_attachments};

pub async fn upload(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Json(image): Json<ImageAttachment>,
) -> Result<Json<serde_json::Value>, ServerError> {
    let image_id = image.image_id;
    server.upload_image(&actor, id, image).await?;
    Ok(Json(serde_json::json!({"image_id":image_id})))
}

pub async fn preview(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((id, image)): Path<(SessionId, RequestId)>,
) -> Result<Response, ServerError> {
    let image = server.session_image(&actor, id, image).await?;
    let bytes = STANDARD
        .decode(image.data_base64)
        .map_err(|_| ServerError::Unavailable)?;
    Ok((
        [
            (header::CONTENT_TYPE, image.media_type),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
        ],
        bytes,
    )
        .into_response())
}

const fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    command_id: CommandId,
    turn_id: TurnId,
    text: String,
    #[serde(default)]
    image_ids: Vec<RequestId>,
    #[serde(default)]
    text_files: Vec<gatehouse_wire::TextAttachment>,
    #[serde(default)]
    attachment_ids: Vec<RequestId>,
    #[serde(default = "default_true")]
    stage_attachments: bool,
}

pub async fn message(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Json(request): Json<Message>,
) -> Result<Json<serde_json::Value>, ServerError> {
    if request.attachment_ids.is_empty() {
        if request.image_ids.len() + request.text_files.len() > gatehouse_wire::MAX_ATTACHMENTS {
            return Err(ServerError::Invalid);
        }
    } else if request.image_ids.len() + request.text_files.len() + request.attachment_ids.len()
        > gatehouse_wire::MAX_MESSAGE_ATTACHMENTS
    {
        return Err(ServerError::Invalid);
    }
    let text = gatehouse_wire::message_with_files(request.text, &request.text_files)
        .map_err(|_| ServerError::Invalid)?;
    let mut images = Vec::new();
    for image in request.image_ids {
        images.push(server.session_image(&actor, id, image).await?);
    }

    let (text, images, message_attachments, fingerprints) = if request.attachment_ids.is_empty() {
        (text, images, Vec::new(), Vec::new())
    } else {
        let resolved = resolve_message_attachments(
            &server,
            &actor,
            ResolveRequest {
                session_id: id,
                turn_id: request.turn_id,
                base_text: text,
                images,
                attachment_ids: &request.attachment_ids,
                stage_attachments: request.stage_attachments,
            },
        )
        .await?;
        (
            resolved.text,
            resolved.images,
            resolved.message_attachments,
            resolved.fingerprints,
        )
    };

    let command = if images.is_empty() {
        HarnessCommand::SendMessage {
            turn_id: request.turn_id,
            text,
        }
    } else {
        HarnessCommand::SendRichMessage {
            turn_id: request.turn_id,
            text,
            images,
        }
    };
    server
        .dispatch_message(
            &actor,
            CommandEnvelope {
                command_id: request.command_id,
                actor_id: actor.actor_id,
                session_id: id,
                command,
            },
            message_attachments,
            fingerprints,
            Vec::new(),
        )
        .await?;
    Ok(Json(serde_json::json!({"accepted":true})))
}
