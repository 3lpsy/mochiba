use sea_orm::DbErr;

const MAX_MESSAGE: usize = 512;

/// Why the database refused to open or migrate, safe to log: no credential survives in it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{class}: {message}")]
pub struct DatabaseFailure {
    pub class: &'static str,
    pub message: String,
}

impl DatabaseFailure {
    pub(crate) fn new(error: &DbErr, url: &str) -> Self {
        let class = match error {
            DbErr::Conn(_) => "connection",
            DbErr::ConnectionAcquire(_) => "connection pool",
            DbErr::Exec(_) => "statement",
            DbErr::Query(_) => "query",
            DbErr::Migration(_) => "migration",
            _ => "database",
        };
        Self {
            class,
            message: redact_credentials(&error.to_string(), url),
        }
    }
}

/// Drops the configured URL, its password and any `user:password@` a driver quoted.
pub(crate) fn redact_credentials(message: &str, url: &str) -> String {
    // A failure after connecting has no URL to drop; an empty pattern would match everywhere.
    let mut message = if url.is_empty() {
        message.to_owned()
    } else {
        message.replace(url, "[database URL]")
    };
    if let Some(password) = url::Url::parse(url)
        .ok()
        .and_then(|url| url.password().map(str::to_owned))
        .filter(|password| !password.is_empty())
    {
        message = message.replace(&password, "[redacted]");
    }
    let mut clean = String::with_capacity(message.len());
    let mut rest = message.as_str();
    while let Some(start) = rest.find("://") {
        let (head, tail) = rest.split_at(start + 3);
        clean.push_str(head);
        let authority = tail
            .find(|character: char| character == '/' || character.is_whitespace())
            .unwrap_or(tail.len());
        rest = match tail[..authority].rfind('@') {
            Some(at) => {
                clean.push_str("[redacted]");
                &tail[at..]
            }
            None => tail,
        };
    }
    clean.push_str(rest);
    clean
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .take(MAX_MESSAGE)
        .collect()
}
