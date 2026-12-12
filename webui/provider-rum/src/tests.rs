use super::*;

#[test]
fn kinds_round_trip_through_their_field_names() {
    for kind in [
        ClientErrorKind::Local,
        ClientErrorKind::Server,
        ClientErrorKind::Transport,
        ClientErrorKind::Panic,
    ] {
        assert_eq!(ClientErrorKind::from_field(Some(kind.as_str())), kind);
    }
    assert_eq!(ClientErrorKind::from_field(None), ClientErrorKind::Local);
    assert_eq!(
        ClientErrorKind::from_field(Some("other")),
        ClientErrorKind::Local
    );
}

#[test]
fn fields_become_one_json_object_of_strings() {
    let fields = [
        ("http_status", "503".to_owned()),
        ("url", "/api/v1/sessions/7/commands?after=c1".to_owned()),
    ];
    let value: serde_json::Value = serde_json::from_str(&fields_json(&fields))
        .unwrap_or_else(|error| unreachable!("fixture: {error}"));
    assert_eq!(
        value,
        serde_json::json!({"http_status": "503", "url": "/api/v1/sessions/7/commands?after=c1"})
    );
}
