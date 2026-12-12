use super::*;

#[test]
fn two_readers_can_resume_independently_after_eviction() {
    let mut history = History::default();
    for i in 1..=6000 {
        assert!(history.append(i, b"line\n".to_vec()));
    }
    let first = history.page(0, true).unwrap();
    assert!(first.history_lost);
    assert_eq!(first.chunks.len(), MAX_LINES);
    assert_eq!(first.chunks[0].sequence, 1001);
    let second = history.page(5500, false).unwrap();
    assert_eq!(second.chunks.len(), 500);
    assert!(!second.history_lost);
    assert_eq!(history.page(0, true).unwrap().chunks.len(), MAX_LINES);
    assert!(history.page(6001, false).is_none());
}

#[test]
fn closed_history_delivers_every_page_before_eof() {
    let mut h = History::default();
    for i in 1..=10 {
        assert!(h.append(i, vec![0; 8192]));
    }
    let first = h.page(0, true).unwrap();
    assert!(!first.is_closed);
    assert_eq!(first.next, 4);
    let last = h.page(8, true).unwrap();
    assert!(last.is_closed);
    assert_eq!(last.chunks.len(), 2);
}

#[test]
fn one_chunk_with_excess_lines_keeps_the_tail_and_marks_the_gap() {
    let mut history = History::default();
    let mut bytes = b"discard me\n".to_vec();
    bytes.extend_from_slice(&b"line\n".repeat(MAX_LINES));
    assert!(history.append(1, bytes));
    let page = history.page(0, false).unwrap();
    assert!(page.history_lost);
    assert_eq!(page.chunks[0].bytes, b"line\n".repeat(MAX_LINES));
}
