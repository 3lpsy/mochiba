pub(super) fn section(diff: &str, filename: &str) -> Option<String> {
    diff.split("\ndiff --git ").find_map(|file| {
        let mut matches = false;
        let mut offset = 0;
        for line in file.split_inclusive('\n') {
            if line.starts_with("@@ ") {
                break;
            }
            if let Some(value) = line
                .strip_prefix("+++ ")
                .or_else(|| line.strip_prefix("--- "))
            {
                let value = unquote(value.trim_end_matches(['\r', '\n', '\t']))?;
                if value
                    .strip_prefix("a/")
                    .or_else(|| value.strip_prefix("b/"))
                    == Some(filename)
                {
                    matches = true;
                }
            }
            offset += line.len();
        }
        if !matches {
            return None;
        }
        let mut patch = file[offset..].to_owned();
        if patch.len() > 65_536 {
            patch.truncate(patch.floor_char_boundary(65_536));
            patch.push_str("\n[Diff truncated]");
        }
        Some(patch)
    })
}
fn unquote(value: &str) -> Option<String> {
    let Some(literal) = value.strip_prefix('"') else {
        return Some(value.to_owned());
    };
    let mut bytes = literal.strip_suffix('"')?.bytes();
    let mut decoded = Vec::with_capacity(literal.len());
    while let Some(c) = bytes.next() {
        if c != b'\\' {
            decoded.push(c);
            continue;
        }
        let escape = bytes.next()?;
        decoded.push(match escape {
            b'0'..=b'3' => {
                let second = bytes.next()?.checked_sub(b'0').filter(|n| *n < 8)?;
                let third = bytes.next()?.checked_sub(b'0').filter(|n| *n < 8)?;
                (escape - b'0') * 64 + second * 8 + third
            }
            b't' => b'\t',
            b'n' => b'\n',
            b'r' => b'\r',
            b'"' | b'\\' => escape,
            _ => return None,
        });
    }
    String::from_utf8(decoded).ok()
}
