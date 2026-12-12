use super::encode;
#[test]
fn terminal_input_encodes_control_navigation_and_unicode() {
    assert_eq!(encode("c", true, false), Some(vec![3]));
    assert_eq!(encode("ArrowUp", false, false), Some(b"\x1b[A".to_vec()));
    assert_eq!(encode("é", false, false), Some("é".as_bytes().to_vec()));
    assert_eq!(encode("x", false, true), Some(b"\x1bx".to_vec()));
    assert_eq!(encode("Shift", false, false), None);
}
#[test]
fn screen_preserves_color_and_cursor_without_interpreting_html() {
    let mut parser = vt100::Parser::new(2, 12, 0);
    parser.process(b"\x1b[31m<b>\x1b[0m");
    let rows = crate::screen::render(parser.screen());
    assert!(rows[0][0].text.contains("<b>"));
    assert!(rows[0][0].style.contains("#cf6666"));
    assert!(
        rows[0]
            .iter()
            .any(|span| span.style.contains("background:#eee"))
    );
}

#[test]
fn terminal_stream_deduplicates_chunks_propagates_gap_and_closes_cleanly() {
    use crate::stream::{apply_terminal_chunk, apply_terminal_output, apply_terminal_state};
    use gatehouse_webui_api::{TerminalChunk, TerminalOutput};

    let mut parser = vt100::Parser::new(4, 20, 0);
    let mut after = 0_u64;
    let mut has_gap = false;

    assert!(apply_terminal_chunk(
        &mut after,
        &mut parser,
        &mut has_gap,
        &TerminalChunk {
            sequence: 1,
            bytes: b"hello ".to_vec(),
        },
    ));
    assert_eq!(after, 1);
    assert!(!has_gap);

    // Stale or duplicate chunk sequences are ignored.
    assert!(!apply_terminal_chunk(
        &mut after,
        &mut parser,
        &mut has_gap,
        &TerminalChunk {
            sequence: 1,
            bytes: b"duplicate".to_vec(),
        },
    ));
    assert!(apply_terminal_chunk(
        &mut after,
        &mut parser,
        &mut has_gap,
        &TerminalChunk {
            sequence: 2,
            bytes: b"world".to_vec(),
        },
    ));
    assert_eq!(after, 2);
    assert_eq!(parser.screen().contents().trim(), "hello world");

    // State frame propagates history_lost and is_closed termination.
    let state = apply_terminal_state(&mut after, &mut has_gap, false, true, 5, true);
    assert_eq!(after, 5);
    assert!(has_gap);
    assert!(state.has_output_gap);
    assert!(!state.needs_catchup);
    assert!(state.is_closed());
    assert!(!state.is_running());

    // State frame ahead of received chunks without history_lost does NOT skip unfetched chunks.
    let mut parser_gap = vt100::Parser::new(4, 20, 0);
    let mut after_gap = 2_u64;
    let mut flag_gap = false;
    let ahead = apply_terminal_state(&mut after_gap, &mut flag_gap, true, false, 5, false);
    assert_eq!(after_gap, 2);
    assert!(!flag_gap);
    assert!(ahead.needs_catchup);
    assert!(apply_terminal_chunk(
        &mut after_gap,
        &mut parser_gap,
        &mut flag_gap,
        &TerminalChunk {
            sequence: 3,
            bytes: b"caught-up".to_vec(),
        },
    ));
    assert_eq!(after_gap, 3);
    assert_eq!(parser_gap.screen().contents().trim(), "caught-up");

    // Initial output page starting after sequence 1 marks output gap.
    let mut parser2 = vt100::Parser::new(4, 20, 0);
    let mut after2 = 0_u64;
    let mut has_gap2 = false;
    let update = apply_terminal_output(
        &mut after2,
        &mut parser2,
        &mut has_gap2,
        &TerminalOutput {
            is_running: true,
            history_lost: false,
            chunks: vec![TerminalChunk {
                sequence: 4,
                bytes: b"resumed".to_vec(),
            }],
            next: 4,
            is_closed: false,
        },
    );
    assert_eq!(after2, 4);
    assert!(update.is_dirty);
    assert!(update.has_output_gap);
    assert!(has_gap2);
    assert!(update.is_running());
    assert!(!update.is_closed());
}

#[test]
fn terminal_selection_formatter_handles_attribution_fencing_and_truncation() {
    use crate::selection::{MAX_TERMINAL_SELECTION_BYTES, format_terminal_selection};

    assert_eq!(format_terminal_selection(1, 1, 1, "   \n\t\n  "), None);

    let single = format_terminal_selection(1, 1, 1, "\n  error: failed  \n\n").unwrap();
    assert_eq!(single, "From Terminal 1:\n```\n  error: failed\n```");

    let split = format_terminal_selection(2, 3, 4, "cargo test\npassed").unwrap();
    assert_eq!(
        split,
        "From Terminal 2 (pane 3):\n```\ncargo test\npassed\n```"
    );

    let fenced = format_terminal_selection(1, 1, 1, "before\n```\ncode\n````\nafter").unwrap();
    assert!(fenced.starts_with("From Terminal 1:\n`````\n"));
    assert!(fenced.ends_with("\n`````"));

    // Multi-byte UTF-8 truncation must land cleanly on a char boundary.
    let huge = "é".repeat(MAX_TERMINAL_SELECTION_BYTES);
    let truncated = format_terminal_selection(1, 1, 1, &huge).unwrap();
    assert!(truncated.contains("… [truncated]"));
    assert!(truncated.len() < huge.len());
}

#[test]
fn unsupported_terminal_error_does_not_enable_retry_loop() {
    use gatehouse_webui_api::ApiError;

    let (message, is_retryable) = crate::view::terminal_error_state(ApiError::Unsupported, false);
    assert_eq!(message, "Terminal unavailable on this runtime");
    assert!(!is_retryable);

    let (uncertain, is_retryable) = crate::view::terminal_error_state(ApiError::Unsupported, true);
    assert_eq!(uncertain, "Terminal unavailable on this runtime");
    assert!(!is_retryable);

    let (transient, is_retryable) = crate::view::terminal_error_state(ApiError::Unavailable, false);
    assert!(transient.contains("Cannot reach the server"));
    assert!(is_retryable);
}
