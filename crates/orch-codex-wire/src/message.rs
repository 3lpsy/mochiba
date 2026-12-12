use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::validation::{MAX_ID_BYTES, MAX_METHOD_BYTES, ensure_json, ensure_text};
use crate::{ServerInteraction, WireError};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RpcId {
    String(String),
    Integer(i64),
}

impl RpcId {
    pub fn ensure_valid(&self) -> Result<(), WireError> {
        if let Self::String(value) = self {
            ensure_text(value, "id", MAX_ID_BYTES)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcRequest<P> {
    pub method: String,
    pub id: RpcId,
    pub params: P,
}

impl<P> RpcRequest<P> {
    pub fn new(method: impl Into<String>, id: RpcId, params: P) -> Result<Self, WireError> {
        let method = method.into();
        ensure_text(&method, "method", MAX_METHOD_BYTES)?;
        id.ensure_valid()?;
        Ok(Self { method, id, params })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcNotification<P> {
    pub method: String,
    pub params: P,
}

impl<P> RpcNotification<P> {
    pub fn new(method: impl Into<String>, params: P) -> Result<Self, WireError> {
        let method = method.into();
        ensure_text(&method, "method", MAX_METHOD_BYTES)?;
        Ok(Self { method, params })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcResponse<T> {
    pub id: RpcId,
    pub result: T,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    fn ensure_valid(&self) -> Result<(), WireError> {
        ensure_text(&self.message, "error.message", 16_384)?;
        if let Some(data) = &self.data {
            ensure_json(data, "error.data")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum IncomingMessage {
    Response { id: RpcId, result: Value },
    Error { id: RpcId, error: RpcError },
    Notification { method: String, params: Value },
    Request(ServerInteraction),
}

impl IncomingMessage {
    pub fn parse(line: &[u8]) -> Result<Self, WireError> {
        let value: Value = serde_json::from_slice(line)?;
        ensure_json(&value, "message")?;
        let object = value.as_object().ok_or(WireError::InvalidMessage)?;
        classify(object)
    }
}

fn classify(object: &Map<String, Value>) -> Result<IncomingMessage, WireError> {
    let has_method = object.contains_key("method");
    let has_id = object.contains_key("id");
    let has_result = object.contains_key("result");
    let has_error = object.contains_key("error");
    match (has_method, has_id, has_result, has_error) {
        (false, true, true, false) => response(object),
        (false, true, false, true) => error(object),
        (true, false, false, false) => notification(object),
        (true, true, false, false) => request(object),
        _ => Err(WireError::InvalidMessage),
    }
}

fn id(object: &Map<String, Value>) -> Result<RpcId, WireError> {
    let id: RpcId =
        serde_json::from_value(object.get("id").cloned().ok_or(WireError::InvalidMessage)?)?;
    id.ensure_valid()?;
    Ok(id)
}

fn response(object: &Map<String, Value>) -> Result<IncomingMessage, WireError> {
    Ok(IncomingMessage::Response {
        id: id(object)?,
        result: object
            .get("result")
            .cloned()
            .ok_or(WireError::InvalidMessage)?,
    })
}

fn error(object: &Map<String, Value>) -> Result<IncomingMessage, WireError> {
    let error: RpcError = serde_json::from_value(
        object
            .get("error")
            .cloned()
            .ok_or(WireError::InvalidMessage)?,
    )?;
    error.ensure_valid()?;
    Ok(IncomingMessage::Error {
        id: id(object)?,
        error,
    })
}

fn method(object: &Map<String, Value>) -> Result<String, WireError> {
    let method = object
        .get("method")
        .and_then(Value::as_str)
        .ok_or_else(|| WireError::invalid("method", "must be a string"))?
        .to_owned();
    ensure_text(&method, "method", MAX_METHOD_BYTES)?;
    Ok(method)
}

fn notification(object: &Map<String, Value>) -> Result<IncomingMessage, WireError> {
    let params = object.get("params").cloned().unwrap_or(Value::Null);
    ensure_json(&params, "params")?;
    Ok(IncomingMessage::Notification {
        method: method(object)?,
        params,
    })
}

fn request(object: &Map<String, Value>) -> Result<IncomingMessage, WireError> {
    let request = ServerInteraction::parse(
        id(object)?,
        method(object)?,
        object.get("params").cloned().unwrap_or(Value::Null),
    )?;
    Ok(IncomingMessage::Request(request))
}

pub fn error_response(id: &RpcId, code: i64, message: &str) -> Result<Value, WireError> {
    id.ensure_valid()?;
    ensure_text(message, "error.message", 16_384)?;
    Ok(json!({"id": id, "error": {"code": code, "message": message}}))
}
