use crate::{ApiError, Client, session};
use gatehouse_cli::{ApiArgs, ApiCommand, ApiLoginArgs, ApiRequestArgs};
use reqwest::Method;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{io::Read, time::Duration};
use zeroize::Zeroizing;

pub async fn run(args: ApiArgs) -> Result<(), ApiError> {
    let mut client = Client::new(
        &args.url,
        args.ca_cert.as_deref(),
        Duration::from_secs(args.timeout_seconds),
    )?;
    if let ApiCommand::Wait { seconds } = &args.command {
        client.wait(*seconds).await?;
        return output(&json!({"ready":true}));
    }
    if let ApiCommand::Login(login) = &args.command {
        return login_session(&args, &client, login).await;
    }
    session::load(&args, &mut client)?;
    let result = match &args.command {
        ApiCommand::Logout => {
            let id = hex::encode(Sha256::digest(client.token()?.as_bytes()));
            let result = client
                .request(Method::DELETE, &format!("/api/v1/tokens/{id}"), None)
                .await;
            if matches!(result, Ok(_) | Err(ApiError::Http { status: 401, .. })) {
                if args.token_file.is_none() {
                    std::fs::remove_file(session::path(&args)?)?;
                }
            } else {
                result?;
            }
            json!({"authenticated":false})
        }
        ApiCommand::Whoami => client.request(Method::GET, "/api/v1/me", None).await?,
        ApiCommand::Get(request) => request_json(&client, Method::GET, request).await?,
        ApiCommand::Post(request) => request_json(&client, Method::POST, request).await?,
        ApiCommand::Put(request) => request_json(&client, Method::PUT, request).await?,
        ApiCommand::Patch(request) => request_json(&client, Method::PATCH, request).await?,
        ApiCommand::Delete(request) => request_json(&client, Method::DELETE, request).await?,
        ApiCommand::BootstrapDev(options) => crate::bootstrap::run(&client, options).await?,
        ApiCommand::Wait { .. } | ApiCommand::Login(_) => unreachable!(),
    };
    output(&result)
}
fn output(value: &Value) -> Result<(), ApiError> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}
async fn request_json(
    client: &Client,
    method: Method,
    request: &ApiRequestArgs,
) -> Result<Value, ApiError> {
    let body = request
        .data_file
        .as_ref()
        .map(|path| {
            let text = if path.as_os_str() == "-" {
                stdin(2 * 1024 * 1024)?
            } else {
                session::read_file(path, 2 * 1024 * 1024, false)?
            };
            serde_json::from_str::<Value>(&text)
                .map_err(|_| ApiError::Invalid("request body must be valid JSON"))
        })
        .transpose()?;
    client.request(method, &request.path, body.as_ref()).await
}
async fn login_session(
    args: &ApiArgs,
    client: &Client,
    login: &ApiLoginArgs,
) -> Result<(), ApiError> {
    if args.token_file.is_some() {
        return Err(ApiError::Invalid(
            "login saves a session; omit --token-file",
        ));
    }
    let password = if let Some(path) = &login.password_file {
        session::read_file(path, 1024, true)?
    } else if login.password_stdin {
        stdin(1024)?
    } else {
        Zeroizing::new(std::env::var(login.password_env.as_deref().unwrap_or("GATEHOUSE_API_PASSWORD"))
            .map_err(|_| ApiError::Invalid("set the login password environment variable or use --password-file/--password-stdin"))?)
    };
    let password = password.trim_end_matches(['\r', '\n']);
    if password.is_empty() || password.len() > 1024 {
        return Err(ApiError::Invalid("invalid login password length"));
    }
    let mut response = client
        .request(
            Method::POST,
            "/api/v1/login",
            Some(&json!({"username":login.username,"password":password})),
        )
        .await?;
    let token = response
        .get_mut("token")
        .and_then(|value| value.take().as_str().map(str::to_owned))
        .ok_or(ApiError::Invalid("login response did not contain a token"))?;
    session::save(args, client, token)?;
    output(&json!({"authenticated":true}))
}
fn stdin(limit: u64) -> Result<Zeroizing<String>, ApiError> {
    let mut text = Zeroizing::new(String::new());
    std::io::stdin().take(limit + 1).read_to_string(&mut text)?;
    if text.len() as u64 > limit {
        return Err(ApiError::Invalid("standard input exceeds size limit"));
    }
    Ok(text)
}
