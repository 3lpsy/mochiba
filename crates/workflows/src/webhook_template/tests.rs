use super::*;
use mochiba_state::ServerError;

#[test]
fn single_pass_interpolation_prevents_recursive_expansion() {
    let body =
        br#"{"title":"{{webhook.body}}","nested":{"a":{"b":{"c":"ok","d":{"too_deep":"x"}}}}}"#;
    let steps = vec![
        "Event={{webhook.event}} Id={{webhook.delivery_id}} Title={{webhook.json.title}} Deep={{webhook.json.nested.a.b.c}} TooDeep={{webhook.json.nested.a.b.c.too_deep}} Missing={{webhook.json.nope}}".into(),
    ];
    let out = render_webhook_steps(
        &steps,
        &WebhookTemplateContext {
            event: Some("push"),
            delivery_id: Some("del-1"),
            raw_body: body,
        },
    )
    .unwrap();
    assert_eq!(
        out[0],
        "Event=push Id=del-1 Title={{webhook.body}} Deep=ok TooDeep= Missing="
    );
}

#[test]
fn utf8_safe_truncation_strips_nuls_and_rejects_empty_steps() {
    let emoji_chunk = "🦀".repeat(1500);
    let json_body = serde_json::json!({ "msg": format!("hi\0{emoji_chunk}") }).to_string();
    let out = render_webhook_steps(
        &[
            "Body: {{webhook.body}}".into(),
            "Leaf: {{webhook.json.msg}}".into(),
        ],
        &WebhookTemplateContext {
            event: None,
            delivery_id: None,
            raw_body: json_body.as_bytes(),
        },
    )
    .unwrap();
    assert!(!out[0].contains('\0'));
    assert!(out[0].len() <= 4096 + 6);
    assert!(!out[1].contains('\0'));
    assert!(out[1].len() <= 512 + 6);

    let err = render_webhook_steps(
        &["   {{webhook.json.missing}}  ".into()],
        &WebhookTemplateContext {
            event: None,
            delivery_id: None,
            raw_body: b"{}",
        },
    )
    .unwrap_err();
    assert!(matches!(err, ServerError::Invalid));
}
