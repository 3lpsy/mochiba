#[derive(Clone)]
pub(crate) struct Line<'a> {
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub kind: char,
    pub text: &'a str,
    pub changed: std::ops::Range<usize>,
}

impl Line<'_> {
    pub fn class(&self) -> &'static str {
        match self.kind {
            '+' => "diff-added",
            '-' => "diff-removed",
            ' ' => "diff-context",
            _ => "diff-meta",
        }
    }
}

pub(crate) struct Patch<'a> {
    pub header: &'a str,
    pub lines: Vec<Line<'a>>,
    pub pairs: Vec<(Option<usize>, Option<usize>)>,
    pub added: usize,
    pub removed: usize,
}

impl<'a> Patch<'a> {
    pub fn parse(patch: &'a str) -> Self {
        let (mut old, mut new) = (0_u32, 0_u32);
        let mut result = Self {
            header: patch,
            lines: Vec::new(),
            pairs: Vec::new(),
            added: 0,
            removed: 0,
        };
        let mut has_hunk = false;
        let mut header_bytes = 0;
        for raw in patch.split_inclusive('\n') {
            let text = raw.trim_end_matches(['\n', '\r']);
            if let Some(header) = text.strip_prefix("@@ -")
                && let Some((left, right)) = header.split_once(" +")
                && let (Some(a), Some(b)) = (start(left), start(right))
            {
                if !has_hunk {
                    result.header = patch[..header_bytes].trim_end_matches(['\r', '\n']);
                }
                has_hunk = true;
                (old, new) = (a, b);
                if a > 1
                    || b > 1
                    || !result.lines.is_empty()
                    || text
                        .split_once(" @@")
                        .is_some_and(|(_, label)| !label.trim().is_empty())
                {
                    result.lines.push(Line {
                        old: None,
                        new: None,
                        kind: '@',
                        changed: 0..0,
                        text,
                    });
                }
                continue;
            }
            if !has_hunk {
                header_bytes += raw.len();
                continue;
            }
            let kind = text.chars().next().unwrap_or(' ');
            let left = matches!(kind, '-' | ' ').then_some(old);
            let right = matches!(kind, '+' | ' ').then_some(new);
            if left.is_some() {
                old = old.saturating_add(1);
            }
            if right.is_some() {
                new = new.saturating_add(1);
            }
            result.added += usize::from(kind == '+');
            result.removed += usize::from(kind == '-');
            result.lines.push(Line {
                old: left,
                new: right,
                kind,
                changed: 0..0,
                text: if matches!(kind, '-' | '+' | ' ') {
                    text.get(1..).unwrap_or_default()
                } else {
                    text
                },
            });
        }
        result.pairs = pair_lines(&mut result.lines);
        result
    }
}

fn start(range: &str) -> Option<u32> {
    range.split([',', ' ']).next()?.parse().ok()
}

fn pair_lines(lines: &mut [Line<'_>]) -> Vec<(Option<usize>, Option<usize>)> {
    let mut result = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if matches!(lines[i].kind, '+' | '-') {
            let start = i;
            while i < lines.len() && lines[i].kind == '-' {
                i += 1;
            }
            let mid = i;
            while i < lines.len() && lines[i].kind == '+' {
                i += 1;
            }
            for j in 0..(mid - start).max(i - mid) {
                let before = (start + j < mid).then_some(start + j);
                let after = (mid + j < i).then_some(mid + j);
                if let (Some(left), Some(right)) = (before, after) {
                    let (old, new) = crate::words::replacement(lines[left].text, lines[right].text);
                    lines[left].changed = old;
                    lines[right].changed = new;
                }
                result.push((before, after));
            }
        } else {
            result.push((Some(i), Some(i)));
            i += 1;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_and_content_with_the_same_prefix_stay_distinct() {
        let patch = Patch::parse(
            "--- a/greeting\n+++ b/greeting\n@@ -36,2 +40,2 @@ function\n---flag\n+++flag\n context",
        );
        assert_eq!(patch.header, "--- a/greeting\n+++ b/greeting");
        assert_eq!((patch.added, patch.removed), (1, 1));
        let pairs: Vec<_> = patch
            .pairs
            .iter()
            .map(|(left, right)| {
                (
                    left.map(|i| &patch.lines[i]),
                    right.map(|i| &patch.lines[i]),
                )
            })
            .collect();
        let (removed, added) = pairs[1];
        assert_eq!(
            (removed.unwrap().old, added.unwrap().new),
            (Some(36), Some(40))
        );
        assert_eq!(added.unwrap().text, "++flag");
        assert_eq!(pairs[2].0.unwrap().old, Some(37));
        assert_eq!(pairs[2].1.unwrap().new, Some(41));
    }
}
