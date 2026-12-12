use std::path::PathBuf;

use tracing_subscriber::EnvFilter;

use crate::Error;

/// The console stream: services log to stdout, one-shot commands to stderr so stdout stays data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Console {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub filter: String,
    pub file: Option<PathBuf>,
    pub json: bool,
    pub console: Console,
}
impl Config {
    pub fn from_env(prefix: &str) -> Result<Self, Error> {
        Self::from_lookup(prefix, |name| std::env::var(name).ok())
    }
    pub fn from_lookup(prefix: &str, get: impl Fn(&str) -> Option<String>) -> Result<Self, Error> {
        let nonempty = |value: Option<String>| value.filter(|v| !v.trim().is_empty());
        let level = nonempty(get(&format!("{prefix}_LOG")))
            .or_else(|| nonempty(get("RUST_LOG")))
            .unwrap_or_else(|| "info".into());
        let cap = if matches!(level.as_str(), "error" | "off") {
            level.as_str()
        } else {
            "warn"
        };
        let filter = format!("sqlx={cap},hyper={cap},h2={cap},reqwest={cap},rustls={cap},{level}");
        EnvFilter::try_new(&filter)?;
        let file = nonempty(get(&format!("{prefix}_LOG_FILE"))).map(PathBuf::from);
        let json = match get(&format!("{prefix}_LOG_FORMAT")).as_deref() {
            None | Some("" | "text") => false,
            Some("json") => true,
            _ => return Err("LOG_FORMAT must be text or json".into()),
        };
        Ok(Self {
            filter,
            file,
            json,
            console: Console::Stdout,
        })
    }
}
