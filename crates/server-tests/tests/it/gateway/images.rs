use crate::support::Fixture;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gatehouse_wire::{ActorId, CommandId, ImageAttachment, RequestId, TurnId};
use http_body_util::BodyExt;
use mochiba_session_images::Images as _;
use mochiba_sessions::{SessionAdmission as _, SessionPolicy as _};
use serde_json::json;
use tower::ServiceExt;

#[tokio::test]
async fn image_upload_validates_raster_and_scope_before_durable_rich_dispatch() {
    let mut fixture = Fixture::new().await;
    let runner = fixture.enroll("images").await;
    let _connection = runner.connect(0).await;
    let start = fixture.start();
    let id = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();
    let mut data = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2, 2)
        .write_to(&mut data, image::ImageFormat::Png)
        .unwrap();
    let image = ImageAttachment {
        image_id: RequestId::new(),
        media_type: "image/png".into(),
        data_base64: STANDARD.encode(data.into_inner()),
    };
    let app = mochiba_router::router(fixture.server.clone());
    let path = format!("/api/v1/sessions/{id}/images");
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &path,
            &serde_json::to_value(&image).unwrap(),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("{path}/{}", image.image_id),
            &json!(null),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "image/png");
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        STANDARD.decode(&image.data_base64).unwrap()
    );
    let mut invalid = image.clone();
    invalid.image_id = RequestId::new();
    invalid.data_base64 = STANDARD.encode(b"not a raster");
    assert!(
        fixture
            .server
            .upload_image(&fixture.admin, id, invalid)
            .await
            .is_err()
    );
    let mut attacker = fixture.admin.clone();
    attacker.actor_id = ActorId::new();
    assert!(
        fixture
            .server
            .session_image(&attacker, id, image.image_id)
            .await
            .is_err()
    );
    let response = app.clone().oneshot(request("POST", &format!("/api/v1/sessions/{id}/messages"),&json!({"command_id":CommandId::new(), "turn_id":TurnId::new(),"text":"", "image_ids":[image.image_id]}))).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let assignment = fixture
        .server
        .store
        .get("assignments", &format!("{}-{:020}", runner.id, 2))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        assignment.value["envelope"]["command"]["images"][0]["data_base64"],
        image.data_base64
    );
    fixture.profile.enabled = false;
    fixture
        .server
        .put_profile(&fixture.admin, Some(1), fixture.profile.clone())
        .await
        .unwrap();
    assert!(
        fixture
            .server
            .session_image(&fixture.admin, id, image.image_id)
            .await
            .is_err()
    );
}
fn request(method: &str, path: &str, body: &serde_json::Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {}", "b".repeat(64)))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}
