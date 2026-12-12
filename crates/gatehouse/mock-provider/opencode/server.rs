//! The `OpenCode` 1.17.7 HTTP server with server-sent events, behind generated Basic auth.

use super::routes::handle;
use crate::common::{Result, process};
use axum::Router;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    process::ExitCode,
    sync::{Arc, Mutex},
};
use tokio::sync::Notify;

const EVENT_LIMIT: usize = 2048;

#[derive(Default)]
pub(super) struct Session {
    pub(super) events: Vec<Value>,
    pub(super) turn: u32,
    pub(super) is_busy: bool,
    pub(super) permission: Value,
}

pub(super) struct Server {
    pub(super) auth: String,
    pub(super) session: String,
    state: Mutex<Session>,
    pub(super) published: Notify,
}

pub(super) type Shared = Arc<Server>;

impl Server {
    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, Session> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn publish(&self, kind: &str, mut properties: Value) {
        properties["sessionID"] = json!(self.session);
        let mut state = self.lock();
        if state.events.len() < EVENT_LIMIT {
            state
                .events
                .push(json!({"type": kind, "properties": properties}));
        } else {
            eprintln!("mock provider opencode: event limit reached, dropping {kind}");
        }
        self.published.notify_waiters();
    }

    pub(super) fn describe_session(&self, query: &BTreeMap<String, String>) -> Value {
        let directory = query.get("directory").cloned().unwrap_or_else(|| {
            std::env::current_dir()
                .map_or_else(|_| String::new(), |path| path.display().to_string())
        });
        json!({"id": self.session, "directory": directory, "title": "Browser fixture", "version": "1.17.7", "permission": self.lock().permission})
    }
}

pub fn run(arguments: &[String]) -> Result {
    let value = |name: &str| {
        arguments
            .iter()
            .position(|argument| argument == name)
            .and_then(|index| arguments.get(index + 1))
            .ok_or_else(|| format!("{name} is required"))
    };
    if value("--hostname")? != "127.0.0.1" {
        return Err("fixture requires loopback".into());
    }
    let port: u16 = value("--port")?.parse()?;
    let secret = |name| std::env::var(name).ok().filter(|value| !value.is_empty());
    let (Some(username), Some(password)) = (
        secret("OPENCODE_SERVER_USERNAME"),
        secret("OPENCODE_SERVER_PASSWORD"),
    ) else {
        return Err("fixture requires generated server authentication".into());
    };
    let server = Arc::new(Server {
        auth: format!(
            "Basic {}",
            base64(format!("{username}:{password}").as_bytes())
        ),
        session: format!("ses_{}", process()),
        state: Mutex::new(Session {
            permission: json!([]),
            ..Session::default()
        }),
        published: Notify::new(),
    });
    tokio::runtime::Runtime::new()?.block_on(async move {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
        // OpenCode names the port it bound, which the driver reads when it passed port 0.
        println!(
            "opencode server listening on http://127.0.0.1:{}",
            listener.local_addr()?.port()
        );
        axum::serve(listener, Router::new().fallback(handle).with_state(server)).await?;
        Ok(ExitCode::SUCCESS)
    })
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let word = chunk.iter().enumerate().fold(0_u32, |word, (index, byte)| {
            word | (u32::from(*byte) << (16 - 8 * index))
        });
        for index in 0..4 {
            out.push(if index <= chunk.len() {
                char::from(ALPHABET[((word >> (18 - 6 * index)) & 63) as usize])
            } else {
                '='
            });
        }
    }
    out
}
