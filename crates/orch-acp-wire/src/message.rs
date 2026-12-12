use serde::{Deserialize, Serialize};
use serde_json::Value;
#[derive(thiserror::Error, Debug)]
#[error("invalid ACP message")]
pub struct WireError;
#[derive(Debug, PartialEq, Eq, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Id {
    Number(i64),
    Text(String),
}
pub enum Frame {
    Request {
        method: String,
        id: Id,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
    Result {
        id: Id,
        result: Value,
    },
    Error {
        id: Id,
        code: i64,
    },
}
pub fn identifier(value: &str) -> Result<&str, WireError> {
    if value.is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
        return Err(WireError);
    }
    Ok(value)
}
impl Frame {
    pub fn parse(line: &[u8]) -> Result<Self, WireError> {
        let mut v: serde_json::Map<String, Value> =
            serde_json::from_slice(line).map_err(|_| WireError)?;
        if v.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Err(WireError);
        }
        let id: Option<Id> = v
            .remove("id")
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| WireError)?;
        if let Some(Id::Text(s)) = &id {
            identifier(s)?;
        }
        match (
            v.remove("method"),
            id,
            v.remove("result"),
            v.remove("error"),
        ) {
            (Some(Value::String(method)), id, None, None) => {
                identifier(&method)?;
                let params = v.remove("params").unwrap_or_default();
                Ok(match id {
                    Some(id) => Self::Request { method, id, params },
                    None => Self::Notification { method, params },
                })
            }
            (None, Some(id), Some(result), None) => Ok(Self::Result { id, result }),
            (None, Some(id), None, Some(err)) => Ok(Self::Error {
                id,
                code: err["code"].as_i64().ok_or(WireError)?,
            }),
            _ => Err(WireError),
        }
    }
}
