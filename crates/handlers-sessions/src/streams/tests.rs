use super::cursor::{
    format_session_event_id, last_event_id_header, parse_session_last_event_id,
    parse_terminal_last_event_id,
};
use axum::http::{HeaderMap, HeaderValue};
use mochiba_state::ServerError;

#[test]
fn parses_composite_and_legacy_session_last_event_ids() {
    assert_eq!(
        parse_session_last_event_id("e:100,m:4").unwrap(),
        (Some(100), Some(4))
    );
    assert_eq!(
        parse_session_last_event_id("e:0,m:0").unwrap(),
        (Some(0), Some(0))
    );
    assert_eq!(
        parse_session_last_event_id("e:42").unwrap(),
        (Some(42), None)
    );
    assert_eq!(parse_session_last_event_id("42").unwrap(), (Some(42), None));
    assert_eq!(format_session_event_id(100, 4), "e:100,m:4");
}

#[test]
fn rejects_malformed_session_and_terminal_last_event_ids() {
    for bad in [
        "",
        " ",
        "-1",
        "+1",
        "e:-1",
        "e:1,m:-2",
        "e:1,m:2,x:3",
        "m:4",
        "e:1,e:2",
        "e:abc",
        "abc",
        "e:1, m:2",
        "99999999999999999999999999999",
    ] {
        assert!(
            matches!(parse_session_last_event_id(bad), Err(ServerError::Invalid)),
            "expected Invalid for session id {bad:?}"
        );
    }
    for bad in ["", "e:1", "-1", "+1", " 1", "1 ", "abc"] {
        assert!(
            matches!(parse_terminal_last_event_id(bad), Err(ServerError::Invalid)),
            "expected Invalid for terminal id {bad:?}"
        );
    }
    assert_eq!(parse_terminal_last_event_id("123").unwrap(), 123);
}

#[test]
fn rejects_duplicate_last_event_id_headers() {
    let mut headers = HeaderMap::new();
    headers.append("last-event-id", HeaderValue::from_static("e:1,m:2"));
    assert_eq!(last_event_id_header(&headers).unwrap(), Some("e:1,m:2"));
    headers.append("last-event-id", HeaderValue::from_static("e:3,m:4"));
    assert!(matches!(
        last_event_id_header(&headers),
        Err(ServerError::Invalid)
    ));
}
