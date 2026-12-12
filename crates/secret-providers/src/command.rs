use crate::{ProviderError, Source};
use gatehouse_trace_context::{Operation, Unit};
use std::{process::Stdio, time::Duration};
use tokio::io::AsyncReadExt;
use zeroize::Zeroizing;

pub(super) async fn resolve(source: &Source) -> Result<Zeroizing<String>, ProviderError> {
    let (executable, token_path) = source.files();
    let token = tokio::fs::File::open(token_path)
        .await
        .map_err(|_| ProviderError::Unavailable)?;
    let mut bytes = Zeroizing::new(String::new());
    token
        .take(16_385)
        .read_to_string(&mut bytes)
        .await
        .map_err(|_| ProviderError::Unavailable)?;
    let token = bytes.trim_end_matches(['\n', '\r']);
    if token.is_empty() || bytes.len() > 16_384 || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(ProviderError::Unavailable);
    }
    // Provider clients must never discover an interactive user's login or persistent cache.
    let home = tempfile::tempdir().map_err(|_| ProviderError::Unavailable)?;
    let mut command = tokio::process::Command::new(executable);
    command
        .env_clear()
        .env("HOME", home.path())
        .current_dir(home.path())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    match source {
        Source::Vault {
            address,
            mount,
            path,
            field,
            ..
        } => {
            command
                .env("VAULT_TOKEN", token)
                .env("VAULT_ADDR", address.as_str())
                .args(["kv", "get"])
                .arg(format!("-mount={mount}"))
                .arg(format!("-field={field}"))
                .arg(path);
        }
        Source::OnePassword { reference, .. } => {
            command.env("OP_SERVICE_ACCOUNT_TOKEN", token).args([
                "read",
                "--no-newline",
                reference,
            ]);
        }
        Source::Bitwarden {
            server, secret_id, ..
        } => {
            command
                .env("BWS_ACCESS_TOKEN", token)
                .args(["secret", "get"])
                .arg(secret_id.to_string())
                .args(["--server-url", server.as_str(), "--output", "json"]);
        }
    }
    let provider = match source {
        Source::Vault { .. } => "vault",
        Source::OnePassword { .. } => "onepassword",
        Source::Bitwarden { .. } => "bitwarden",
    };
    // The unit names the provider only: the command's arguments carry the secret's location.
    let output = Unit::new(Operation::SecretFetch)
        .with_action(provider)
        .run_result(async {
            tokio::time::timeout(Duration::from_secs(10), run(command))
                .await
                .map_err(|_| ProviderError::Unavailable)?
        })
        .await?;
    if matches!(source, Source::Bitwarden { .. }) {
        #[derive(serde::Deserialize)]
        struct Secret {
            value: String,
        }
        let secret: Secret =
            serde_json::from_slice(&output).map_err(|_| ProviderError::Unavailable)?;
        return Ok(Zeroizing::new(secret.value));
    }
    let text = std::str::from_utf8(&output).map_err(|_| ProviderError::Unavailable)?;
    Ok(Zeroizing::new(text.to_owned()))
}

async fn run(mut command: tokio::process::Command) -> Result<Zeroizing<Vec<u8>>, ProviderError> {
    let mut child = command.spawn().map_err(|_| ProviderError::Unavailable)?;
    let output = child.stdout.take().ok_or(ProviderError::Unavailable)?;
    let mut bytes = Zeroizing::new(Vec::new());
    output
        .take(131_073)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| ProviderError::Unavailable)?;
    // An oversized answer is refused before waiting: the child may still be writing.
    if bytes.len() > 131_072 {
        return Err(ProviderError::Unavailable);
    }
    let status = child.wait().await.map_err(|_| ProviderError::Unavailable)?;
    if let Some(code) = status.code() {
        gatehouse_trace_context::note_exit_code(code);
    }
    if !status.success() {
        return Err(ProviderError::Unavailable);
    }
    Ok(bytes)
}
