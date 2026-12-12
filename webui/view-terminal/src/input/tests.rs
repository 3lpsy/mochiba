use super::committed;
#[test]
fn mobile_input_commits_unicode_newlines_and_deletion_once() {
    assert_eq!(committed(" 世界"), Some("世界".as_bytes().to_vec()));
    assert_eq!(committed(" echo hello\n"), Some(b"echo hello\r".to_vec()));
    assert_eq!(committed(" \r\n"), Some(vec![13]));
    assert_eq!(committed(""), Some(vec![127]));
    assert_eq!(committed(" "), None);
    assert_eq!(committed("  "), Some(vec![32]));
}
