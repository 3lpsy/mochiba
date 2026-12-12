use crate::presentation::*;
use gatehouse_wire::ChangedFile;

fn file(index: &str, worktree: &str) -> ChangedFile {
    ChangedFile {
        path: "src/main.rs".into(),
        previous_path: None,
        index_status: index.into(),
        worktree_status: worktree.into(),
    }
}

#[test]
fn staged_and_worktree_changes_remain_distinct() {
    let mixed = file("M", "M");
    assert!(is_in_group(&mixed, true));
    assert!(is_in_group(&mixed, false));
    assert!(!is_in_group(&file("?", "?"), true));
    assert!(is_in_group(&file("?", "?"), false));
    assert!(is_deleted(&file(" ", "D")));
    assert!(is_deleted(&file("D", " ")));
    assert!(!is_deleted(&file("M", "M")));
}
