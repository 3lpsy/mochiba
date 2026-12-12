//! Wire schema for `uishot` fixture bundles.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Current `uishot` fixture schema version.
pub const SCHEMA_VERSION: u32 = 1;

/// Full fixture bundle emitted by `--all` or no arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixtureBundle {
    pub schema_version: u32,
    pub base_path: String,
    pub scenarios: BTreeMap<String, Scenario>,
}

/// One mocked browser state and its API route responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scenario {
    pub description: String,
    pub cookies: BTreeMap<String, String>,
    pub local_storage: BTreeMap<String, String>,
    pub clock_epoch_ms: i64,
    pub routes: Vec<Route>,
    pub sse: Vec<SseRoute>,
}

/// One mocked HTTP response serialized from real Gatehouse wire DTOs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    pub method: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_contains: Option<String>,
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Value,
}

impl Route {
    /// Builds a 200 JSON GET route from a typed wire DTO.
    pub fn get_ok<T: Serialize>(
        path: impl Into<String>,
        data: &T,
    ) -> Result<Self, serde_json::Error> {
        Self::json_ok("GET", path, None, data)
    }

    /// Builds a 200 JSON POST route from a typed wire DTO.
    pub fn post_ok<T: Serialize>(
        path: impl Into<String>,
        data: &T,
    ) -> Result<Self, serde_json::Error> {
        Self::json_ok("POST", path, None, data)
    }

    /// Builds a 200 JSON POST route matched only when the request body contains `body_contains`.
    pub fn post_matching_ok<T: Serialize>(
        path: impl Into<String>,
        body_contains: impl Into<String>,
        data: &T,
    ) -> Result<Self, serde_json::Error> {
        Self::json_ok("POST", path, Some(body_contains.into()), data)
    }

    /// Builds a 200 JSON PUT route from a typed wire DTO.
    pub fn put_ok<T: Serialize>(
        path: impl Into<String>,
        data: &T,
    ) -> Result<Self, serde_json::Error> {
        Self::json_ok("PUT", path, None, data)
    }

    /// Builds a 200 JSON PATCH route from a typed wire DTO.
    pub fn patch_ok<T: Serialize>(
        path: impl Into<String>,
        data: &T,
    ) -> Result<Self, serde_json::Error> {
        Self::json_ok("PATCH", path, None, data)
    }

    /// Builds a 200 JSON DELETE route from a typed wire DTO.
    pub fn delete_ok<T: Serialize>(
        path: impl Into<String>,
        data: &T,
    ) -> Result<Self, serde_json::Error> {
        Self::json_ok("DELETE", path, None, data)
    }

    /// Builds a JSON error GET route with the given HTTP status and message.
    pub fn get_error(path: impl Into<String>, status: u16, message: impl Into<String>) -> Self {
        Self::json_error("GET", path, None, status, message)
    }

    /// Builds a JSON error POST route with the given HTTP status and message.
    pub fn post_error(path: impl Into<String>, status: u16, message: impl Into<String>) -> Self {
        Self::json_error("POST", path, None, status, message)
    }

    /// Builds a JSON error PATCH route with the given HTTP status and message.
    pub fn patch_error(path: impl Into<String>, status: u16, message: impl Into<String>) -> Self {
        Self::json_error("PATCH", path, None, status, message)
    }

    fn json_error(
        method: &str,
        path: impl Into<String>,
        body_contains: Option<String>,
        status: u16,
        message: impl Into<String>,
    ) -> Self {
        Self {
            method: method.to_owned(),
            path: path.into(),
            body_contains,
            status,
            headers: json_headers(),
            body: json!({ "error": message.into() }),
        }
    }

    fn json_ok<T: Serialize>(
        method: &str,
        path: impl Into<String>,
        body_contains: Option<String>,
        data: &T,
    ) -> Result<Self, serde_json::Error> {
        Ok(Self {
            method: method.to_owned(),
            path: path.into(),
            body_contains,
            status: 200,
            headers: json_headers(),
            body: serde_json::to_value(data)?,
        })
    }
}

/// One mocked SSE stream route for authenticated session, catalog, or terminal streams.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SseRoute {
    pub path: String,
    pub events: Vec<SseEvent>,
}

/// One mocked server-sent event frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SseEvent {
    pub event: Option<String>,
    pub id: Option<String>,
    pub data: Value,
}

fn json_headers() -> BTreeMap<String, String> {
    BTreeMap::from([("content-type".to_owned(), "application/json".to_owned())])
}
