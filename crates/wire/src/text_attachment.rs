use crate::{EnsureValid, ValidationErrors};
use serde::{Deserialize, Serialize};
use std::fmt::Write;

pub const MAX_ATTACHMENTS: usize = 4;
pub const MAX_TEXT_FILE_BYTES: usize = 32 * 1024;
pub const MAX_RICH_TEXT_BYTES: usize = 256 * 1024;
pub const MAX_RICH_MESSAGE_BYTES: usize = 900 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TextAttachment {
    pub name: String,
    pub text: String,
}
impl EnsureValid for TextAttachment {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        if self.name.trim().is_empty()
            || self.name.len() > 200
            || self.name.contains(['/', '\\'])
            || self.name.chars().any(char::is_control)
        {
            return Err(ValidationErrors::one(
                "name",
                "filename",
                "a single file name is required",
            ));
        }
        if self.text.is_empty()
            || self.text.len() > MAX_TEXT_FILE_BYTES
            || self
                .text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err(ValidationErrors::one(
                "text",
                "text_file",
                "a UTF-8 text file of at most 32 KiB is required",
            ));
        }
        Ok(())
    }
}

/// A fence longer than any in the file keeps its contents together in text-only harnesses.
pub fn message_with_files(
    mut message: String,
    files: &[TextAttachment],
) -> Result<String, ValidationErrors> {
    if files.is_empty() {
        return Ok(message);
    }
    if files.len() > MAX_ATTACHMENTS || message.len() > MAX_RICH_TEXT_BYTES {
        return Err(ValidationErrors::one(
            "attachments",
            "too_large",
            "attachment limit exceeded",
        ));
    }
    for file in files {
        file.ensure_valid()?;
    }
    for file in files {
        if !message.is_empty() {
            message.push_str("\n\n");
        }
        let longest = file
            .text
            .split(|c| c != '~')
            .map(str::len)
            .max()
            .unwrap_or(0);
        let fence = "~".repeat((longest + 1).max(3));
        write!(
            &mut message,
            "File: {}\n{fence}\n{}\n{fence}",
            file.name, file.text
        )
        .expect("writing to String");
    }
    if message.len() > MAX_RICH_TEXT_BYTES {
        return Err(ValidationErrors::one(
            "attachments",
            "too_large",
            "message and files exceed the text limit",
        ));
    }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_file_content_and_bounds_it_before_delivery() {
        let file = TextAttachment {
            name: "example.md".into(),
            text: "### Details\n~~~\n<html>".into(),
        };
        assert_eq!(
            message_with_files("Review this.".into(), std::slice::from_ref(&file)).unwrap(),
            "Review this.\n\nFile: example.md\n~~~~\n### Details\n~~~\n<html>\n~~~~"
        );
        assert!(
            message_with_files(
                String::new(),
                &[TextAttachment {
                    name: "../note".into(),
                    ..file.clone()
                }]
            )
            .is_err()
        );
        assert!(
            message_with_files(
                String::new(),
                &[TextAttachment {
                    text: "\0binary".into(),
                    ..file.clone()
                }]
            )
            .is_err()
        );
        assert!(message_with_files(String::new(), &vec![file; MAX_ATTACHMENTS + 1]).is_err());
    }
}
