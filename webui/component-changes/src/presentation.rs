use gatehouse_wire::ChangedFile;

pub(crate) fn is_in_group(file: &ChangedFile, is_staged: bool) -> bool {
    if is_staged {
        !matches!(file.index_status.as_str(), " " | "?")
    } else {
        file.worktree_status != " "
    }
}

pub(crate) fn is_deleted(file: &ChangedFile) -> bool {
    file.worktree_status == "D" || (file.index_status == "D" && file.worktree_status == " ")
}

pub(crate) fn status_label(file: &ChangedFile, is_staged: bool) -> &'static str {
    let status = if is_staged {
        &file.index_status
    } else {
        &file.worktree_status
    };
    match status.as_str() {
        "M" => "Modified",
        "A" => "Added",
        "D" => "Deleted",
        "R" => "Renamed",
        "C" => "Copied",
        "U" => "Conflict",
        "T" => "Type changed",
        "?" => "New",
        _ => "Changed",
    }
}
