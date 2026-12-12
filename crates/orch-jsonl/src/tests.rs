use serde_json::json;

use crate::{FrameError, LineDecoder, encode_json_line};

#[test]
fn decoder_handles_split_and_multiple_lines() {
    let mut decoder = LineDecoder::new(64).unwrap();
    let partial = decoder.push(br#"{"a":"#).unwrap();
    assert!(partial.is_empty(), "not empty: {partial:?}");
    let lines = decoder.push(b"1}\n\r\n{\"b\":2}\r\n").unwrap();
    assert_eq!(lines, vec![br#"{"a":1}"#.to_vec(), br#"{"b":2}"#.to_vec()]);
    decoder.ensure_finished().unwrap();
}

#[test]
fn decoder_rejects_unbounded_input() {
    let mut decoder = LineDecoder::new(4).unwrap();
    assert!(matches!(
        decoder.push(b"12345"),
        Err(FrameError::TooLarge { limit: 4 })
    ));
}

#[test]
fn encoder_appends_one_newline() {
    let encoded = encode_json_line(&json!({"hello": "world"}), 64).unwrap();
    assert_eq!(encoded.last(), Some(&b'\n'));
}
