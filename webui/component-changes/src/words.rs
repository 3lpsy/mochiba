use std::ops::Range;

pub(crate) fn replacement(before: &str, after: &str) -> (Range<usize>, Range<usize>) {
    let prefix = matching_bytes(before.chars(), after.chars());
    let suffix = matching_bytes(
        before[prefix..].chars().rev(),
        after[prefix..].chars().rev(),
    );
    let old = prefix..before.len() - suffix;
    let new = prefix..after.len() - suffix;
    if old.is_empty() || new.is_empty() {
        return (old, new);
    }
    (whole_words(before, old), whole_words(after, new))
}

fn matching_bytes(left: impl Iterator<Item = char>, right: impl Iterator<Item = char>) -> usize {
    left.zip(right)
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum()
}

fn is_identifier(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

fn whole_words(text: &str, mut change: Range<usize>) -> Range<usize> {
    let changed = &text[change.clone()];
    if changed.starts_with(is_identifier) {
        change.start = text[..change.start].trim_end_matches(is_identifier).len();
    }
    if changed.ends_with(is_identifier) {
        change.end = text.len() - text[change.end..].trim_start_matches(is_identifier).len();
    }
    change
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacements_keep_whole_identifiers_and_utf8_boundaries() {
        for (old, new, removed, added) in [
            (
                "let 价格 = \"café\";",
                "let 价格 = \"caffè\";",
                "café",
                "caffè",
            ),
            (
                "let retry_count = x;",
                "let retry_limit = x;",
                "retry_count",
                "retry_limit",
            ),
            ("say(\"🌲\");", "say(\"🌳\");", "🌲", "🌳"),
            ("call(one);", "call(one, two);", "", ", two"),
            ("  spaced", " spaced", " ", ""),
            ("same", "same", "", ""),
            ("", "鹿", "", "鹿"),
        ] {
            let (left, right) = replacement(old, new);
            assert_eq!((&old[left], &new[right]), (removed, added));
        }
    }
}
