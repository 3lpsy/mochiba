use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MentionKind {
    Reference,
    Skill,
    Command,
    PullRequest,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    pub kind: MentionKind,
    pub query: String,
    range: Range<usize>,
}
impl Mention {
    pub fn at(text: &str, cursor: usize) -> Option<Self> {
        let before = text.get(..cursor)?;
        let is_separator =
            |offset: usize, c: char| c.is_whitespace() && !text[..offset].ends_with('\\');
        let start = before
            .char_indices()
            .rev()
            .find(|(i, c)| is_separator(*i, *c))
            .map_or(0, |(i, c)| i + c.len_utf8());
        let token = before.get(start..)?;
        let kind = match token.as_bytes().first()? {
            b'@' => MentionKind::Reference,
            b'$' => MentionKind::Skill,
            b'/' => MentionKind::Command,
            b'#' => MentionKind::PullRequest,
            _ => return None,
        };
        if token.len() > 512 {
            return None;
        }
        let end = text[cursor..]
            .char_indices()
            .find(|(i, c)| is_separator(cursor + *i, *c))
            .map_or(text.len(), |(i, _)| cursor + i);
        Some(Self {
            kind,
            query: token[1..].replace("\\ ", " "),
            range: start..end,
        })
    }
    pub fn replace(&self, draft: &str, insert: &str) -> (String, usize) {
        let mut result = draft.to_owned();
        result.replace_range(self.range.clone(), insert);
        (result, self.range.start + insert.len())
    }
    pub fn has_following_separator(&self, draft: &str) -> bool {
        draft[self.range.end..].starts_with(char::is_whitespace)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completes_a_token_at_the_caret_without_losing_the_rest_of_the_draft() {
        let draft = "🙂 See @src/old.rs for details";
        let cursor = draft.find("old").unwrap();
        let token = Mention::at(draft, cursor).unwrap();
        assert_eq!(token.query, "src/");
        assert_eq!(
            token.replace(draft, "@src/lib.rs").0,
            "🙂 See @src/lib.rs for details"
        );
        assert!(Mention::at("alice@example.com", 17).is_none());
    }
}
