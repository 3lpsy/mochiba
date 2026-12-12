use crate::{EnsureValid, HarnessCommand, ImageAttachment, RequestId, TurnId};
use base64::{Engine as _, engine::general_purpose::STANDARD};

#[test]
fn rich_messages_bound_decoded_images_and_encoded_delivery() {
    let mut image = ImageAttachment {
        image_id: RequestId::new(),
        media_type: "image/png".into(),
        data_base64: STANDARD.encode(vec![0; crate::MAX_IMAGE_BYTES]),
    };
    image.ensure_valid().unwrap();
    let command = HarnessCommand::SendRichMessage {
        turn_id: TurnId::new(),
        text: String::new(),
        images: vec![image.clone()],
    };
    command.ensure_valid().unwrap();
    image.data_base64 = STANDARD.encode(vec![0; crate::MAX_IMAGE_BYTES + 1]);
    assert!(image.ensure_valid().is_err());
    for text in ["\0".to_owned(), "a".repeat(crate::MAX_RICH_TEXT_BYTES + 1)] {
        let HarnessCommand::SendRichMessage {
            turn_id, images, ..
        } = command.clone()
        else {
            unreachable!()
        };
        assert!(
            HarnessCommand::SendRichMessage {
                turn_id,
                text,
                images
            }
            .ensure_valid()
            .is_err()
        );
    }
}

#[test]
fn four_small_images_fit_but_two_full_images_exceed_delivery_limit() {
    let image = |n| ImageAttachment {
        image_id: RequestId::new(),
        media_type: "image/png".into(),
        data_base64: STANDARD.encode(vec![0; n]),
    };
    let message = |n, size| HarnessCommand::SendRichMessage {
        turn_id: TurnId::new(),
        text: "Review".into(),
        images: (0..n).map(|_| image(size)).collect(),
    };
    assert!(message(crate::MAX_ATTACHMENTS, 128).ensure_valid().is_ok());
    assert!(message(2, crate::MAX_IMAGE_BYTES).ensure_valid().is_err());
}
