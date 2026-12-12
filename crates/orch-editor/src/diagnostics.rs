use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncReadExt};

pub(crate) type Diagnostic = Arc<Mutex<&'static str>>;

// Only known error categories leave the worker. Extension output can contain workspace secrets.
pub(crate) async fn drain(mut reader: impl AsyncRead + Unpin, diagnostic: Diagnostic) {
    let mut bytes = [0; 4096];
    while let Ok(count) = reader.read(&mut bytes).await {
        if count == 0 {
            break;
        }
        if let Some(category) = classify(&String::from_utf8_lossy(&bytes[..count]))
            && let Ok(mut last) = diagnostic.lock()
        {
            *last = category;
        }
    }
}
pub(crate) fn classify(text: &str) -> Option<&'static str> {
    [
        ("EACCES", "permission_denied"),
        ("EADDRINUSE", "socket_in_use"),
        ("MODULE_NOT_FOUND", "missing_node_dependency"),
        ("Cannot find module", "missing_node_dependency"),
        ("GLIBC_", "incompatible_system_library"),
        ("ENOENT", "missing_file"),
        ("Unknown option", "unsupported_code_server_version"),
    ]
    .into_iter()
    .find_map(|(marker, category)| text.contains(marker).then_some(category))
}

#[cfg(test)]
mod tests;
