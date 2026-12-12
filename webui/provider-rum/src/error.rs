#[cfg(target_arch = "wasm32")]
use crate::web;

/// What failed, sent as `context.error_kind` and part of the error's fingerprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientErrorKind {
    /// The client's own code: decoding, state, rendering.
    Local,
    /// The server answered with an error status.
    Server,
    /// The request never got an answer.
    Transport,
    Panic,
}

impl ClientErrorKind {
    /// The kind a logging event names in its `error_kind` field; anything else is `Local`.
    #[must_use]
    pub fn from_field(value: Option<&str>) -> Self {
        match value {
            Some("server") => Self::Server,
            Some("transport") => Self::Transport,
            Some("panic") => Self::Panic,
            _ => Self::Local,
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Server => "server",
            Self::Transport => "transport",
            Self::Panic => "panic",
        }
    }
}

/// One client error as the logging layer saw it. The loader redacts credentials before sending.
#[derive(Clone, Copy, Debug)]
pub struct ClientError<'a> {
    pub kind: ClientErrorKind,
    pub target: &'a str,
    pub message: &'a str,
    /// Event fields such as `http_status`, `http_method`, `url` and `server_error`.
    pub fields: &'a [(&'a str, String)],
    pub file: Option<&'a str>,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

/// The fields as the JSON object the loader's bridge takes.
#[must_use]
pub fn fields_json(fields: &[(&str, String)]) -> String {
    let object: serde_json::Map<String, serde_json::Value> = fields
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone().into()))
        .collect();
    serde_json::Value::Object(object).to_string()
}

pub fn report_error(error: &ClientError<'_>) {
    #[cfg(target_arch = "wasm32")]
    web::rum_report_error(
        error.kind.as_str(),
        error.target,
        error.message,
        &fields_json(error.fields),
        error.file.unwrap_or_default(),
        error.line.unwrap_or_default(),
        error.column.unwrap_or_default(),
    );
    #[cfg(not(target_arch = "wasm32"))]
    let _ = error;
}
