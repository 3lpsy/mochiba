use gatehouse_wire::ChangedFile;
use std::io;

pub(super) fn is_visible(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|part| {
            !part.is_empty()
                && !matches!(part, "." | "..")
                && !part.contains('\\')
                && !gatehouse_wire::is_protected_workspace_name(part)
        })
}

pub(super) fn branch(header: &[u8]) -> Option<String> {
    let name = std::str::from_utf8(header).ok()?.strip_prefix("## ")?;
    let name = match name {
        "HEAD (no branch)" => "HEAD",
        _ => name
            .strip_prefix("No commits yet on ")
            .or_else(|| name.strip_prefix("Initial commit on "))
            .unwrap_or_else(|| name.split("...").next().unwrap_or(name)),
    };
    gatehouse_wire::is_git_ref(name).then(|| name.to_owned())
}

pub(super) fn parse(bytes: &[u8]) -> io::Result<(Vec<ChangedFile>, bool)> {
    let mut pieces = bytes.split_inclusive(|b| *b == 0);
    let mut files = Vec::new();
    let mut truncated = false;
    while let Some(record) = pieces.next() {
        if record.last() != Some(&0) {
            truncated = true;
            break;
        }
        if record.len() < 5 || record[2] != b' ' {
            return Err(io::Error::other("invalid Git status record"));
        }
        let path = std::str::from_utf8(&record[3..record.len() - 1]).ok();
        let previous = if matches!(record[0], b'R' | b'C') || matches!(record[1], b'R' | b'C') {
            let Some(previous) = pieces.next().filter(|p| p.last() == Some(&0)) else {
                truncated = true;
                break;
            };
            std::str::from_utf8(&previous[..previous.len() - 1]).ok()
        } else {
            None
        };
        let Some(path) = path.filter(|p| is_visible(p)) else {
            continue;
        };
        if previous.is_some_and(|p| !is_visible(p)) {
            continue;
        }
        if files.len() == 256 {
            truncated = true;
            break;
        }
        files.push(ChangedFile {
            path: path.into(),
            previous_path: previous.map(str::to_owned),
            index_status: char::from(record[0]).to_string(),
            worktree_status: char::from(record[1]).to_string(),
        });
    }
    Ok((files, truncated))
}
