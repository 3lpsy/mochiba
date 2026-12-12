use super::{authority::ensure_authority, framing::Request};
use crate::gateway::InstalledGrant;
use crate::{HttpRequest, NetworkError, ServiceGateway};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

pub(super) async fn forward(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    mut request: Request,
    gateway: &ServiceGateway,
    grant: &InstalledGrant,
    absolute: bool,
) -> Result<(), NetworkError> {
    ensure_authority(
        request.headers.get("host").ok_or(NetworkError::Denied)?,
        &grant.grant,
    )?;
    if absolute {
        let target = url::Url::parse(&request.target).map_err(|_| NetworkError::Denied)?;
        if target.scheme() != "http"
            || target.username() != ""
            || target.password().is_some()
            || target.fragment().is_some()
        {
            return Err(NetworkError::Denied);
        }
        let authority = &request.target["http://".len()..];
        ensure_authority(
            authority.split('/').next().ok_or(NetworkError::Denied)?,
            &grant.grant,
        )?;
        target[url::Position::BeforePath..].clone_into(&mut request.target);
    }
    for name in [
        "host",
        "content-length",
        "connection",
        "proxy-authorization",
        "proxy-authenticate",
        "te",
        "trailer",
        "keep-alive",
    ] {
        request.headers.remove(name);
    }
    let response = gateway
        .request_with_headers(
            grant.grant.owner_id,
            grant.grant.session_id,
            &grant.grant.id,
            HttpRequest {
                method: request.method,
                path: request.target,
                content_type: request.headers.remove("content-type"),
                body: request.body,
            },
            request.headers,
        )
        .await;
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            let status = if matches!(error, NetworkError::StreamingUnsupported) {
                501
            } else {
                502
            };
            stream.write_all(format!("HTTP/1.1 {status} Upstream Rejected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await?;
            stream.shutdown().await?;
            return Err(error);
        }
    };
    let content_type = response
        .content_type
        .map_or(String::new(), |value| format!("Content-Type: {value}\r\n"));
    stream.write_all(format!("HTTP/1.1 {} Upstream\r\nContent-Length: {}\r\n{content_type}Connection: close\r\n\r\n",
        response.status, response.body.len()).as_bytes()).await?;
    stream.write_all(&response.body).await?;
    stream.shutdown().await?;
    Ok(())
}
