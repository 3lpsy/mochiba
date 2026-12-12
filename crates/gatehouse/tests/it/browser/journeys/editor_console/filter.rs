use super::super::editor::Context;
use thirtyfour::BrowserLogEntry;

pub fn is_expected(entry: &BrowserLogEntry, context: Option<&Context>) -> bool {
    let Some(context) = context else {
        return false;
    };
    let Some(rest) = entry
        .message
        .strip_prefix(&context.prefix)
        .and_then(|s| s.strip_prefix("stable-"))
    else {
        return false;
    };
    let Some((revision, rest)) = rest.split_once("/static/") else {
        return false;
    };
    if revision.len() != 40
        || !revision
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return false;
    }
    if entry.source.as_deref() == Some("network") {
        return ["vsda.js","vsda_bg.wasm"].iter().any(|file|rest==format!("node_modules/vsda/rust/web/{file} - Failed to load resource: the server responded with a status of 404 (Not Found)"));
    }
    if entry.source.as_deref() != Some("console-api") || entry.timestamp < context.closed_at {
        return false;
    }
    let Some(rest) = rest.strip_prefix("out/vs/code/browser/workbench/workbench.js ") else {
        return false;
    };
    let Some((position, message)) = rest.split_once(' ') else {
        return false;
    };
    let Some((line, column)) = position.split_once(':') else {
        return false;
    };
    if line.is_empty()
        || column.is_empty()
        || !line
            .bytes()
            .chain(column.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return false;
    }
    if message.ends_with("\"[lifecycle] Long running operations during shutdown are unsupported in the web (id: join.disconnectRemote)\""){return true;}
    let Some(remote) = message
        .split_once("Unable to read file 'vscode-remote://localhost:")
        .map(|(_, s)| s)
    else {
        return false;
    };
    let Some((port, path)) = remote.split_once('/') else {
        return false;
    };
    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    ["settings", "tasks", "launch", "mcp"].iter().any(|name| {
        path.starts_with(&format!(
            "{}/.vscode/{name}.json' (Canceled: Canceled)",
            context.workspace.trim_start_matches('/')
        ))
    })
}
