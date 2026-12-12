use super::validate::{finish_created, is_valid_repo_segment};
use crate::{
    Error, ForgeKind,
    ssrf::{OutboundHttpPolicy, build_pinned_client},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::fmt::Write;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedRepository {
    pub clone_url: String,
    pub api_url: String,
    pub web_url: Option<String>,
}

pub struct CreateRepoParams<'a> {
    pub kind: ForgeKind,
    pub api_base: &'a Url,
    pub token: &'a str,
    pub api_username: Option<&'a str>,
    pub owner: Option<&'a str>,
    pub name: &'a str,
    pub description: Option<&'a str>,
    pub private: bool,
}

/// Creates a remote repository on GitHub, Forgejo, or GitLab with SSRF and host-affinity checks.
pub async fn create_remote_repository(
    policy: &OutboundHttpPolicy,
    params: CreateRepoParams<'_>,
) -> Result<CreatedRepository, Error> {
    if !is_valid_repo_segment(params.name) {
        return Err(Error::Configuration);
    }
    if let Some(owner) = params.owner
        && !is_valid_repo_segment(owner)
    {
        return Err(Error::Configuration);
    }
    if params
        .description
        .is_some_and(|d| d.len() > 1024 || d.chars().any(char::is_control))
    {
        return Err(Error::Configuration);
    }
    let created = async {
        match params.kind {
            ForgeKind::Github => create_github(policy, &params).await,
            ForgeKind::Forgejo => create_forgejo(policy, &params).await,
            ForgeKind::Gitlab => create_gitlab(policy, &params).await,
            ForgeKind::Git => Err(Error::Denied),
            ForgeKind::Bitbucket | ForgeKind::Azure => Err(Error::Configuration),
        }
    };
    gatehouse_trace_context::operation_result(
        gatehouse_trace_context::Operation::ForgeCall,
        created,
    )
    .await
}

async fn create_github(
    policy: &OutboundHttpPolicy,
    params: &CreateRepoParams<'_>,
) -> Result<CreatedRepository, Error> {
    let path = match params.owner {
        Some(owner) => format!("orgs/{owner}/repos"),
        None => "user/repos".to_owned(),
    };
    let url = join_api_path(params.api_base, &path);
    let client = build_pinned_client(policy, &url).await?;
    let body = json!({
        "name": params.name,
        "description": params.description.unwrap_or(""),
        "private": params.private,
        "auto_init": false,
    });
    let response = client
        .post(url)
        .bearer_auth(params.token)
        .header("Accept", "application/vnd.github+json")
        .json(&body)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    let data = parse_json_response(response).await?;
    let clone_url = data["clone_url"].as_str().ok_or(Error::Response)?;
    let api_url = data["url"].as_str().ok_or(Error::Response)?;
    finish_created(
        policy,
        params.api_base,
        clone_url,
        api_url,
        data["html_url"].as_str(),
    )
}

async fn create_forgejo(
    policy: &OutboundHttpPolicy,
    params: &CreateRepoParams<'_>,
) -> Result<CreatedRepository, Error> {
    let path = match params.owner {
        Some(owner) => format!("orgs/{owner}/repos"),
        None => "user/repos".to_owned(),
    };
    let url = join_api_path(params.api_base, &path);
    let client = build_pinned_client(policy, &url).await?;
    let body = json!({
        "name": params.name,
        "description": params.description.unwrap_or(""),
        "private": params.private,
        "auto_init": false,
    });
    let response = client
        .post(url)
        .header("Authorization", format!("token {}", params.token))
        .json(&body)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    let data = parse_json_response(response).await?;
    let clone_url = data["clone_url"].as_str().ok_or(Error::Response)?;
    let full_name = data["full_name"].as_str();
    let api_url = if let Some(url) = data["url"].as_str() {
        url.to_owned()
    } else {
        let slug = full_name.ok_or(Error::Response)?;
        join_api_path(params.api_base, &format!("repos/{slug}")).to_string()
    };
    finish_created(
        policy,
        params.api_base,
        clone_url,
        &api_url,
        data["html_url"].as_str(),
    )
}

async fn create_gitlab(
    policy: &OutboundHttpPolicy,
    params: &CreateRepoParams<'_>,
) -> Result<CreatedRepository, Error> {
    let mut payload = json!({
        "name": params.name,
        "path": params.name,
        "description": params.description.unwrap_or(""),
        "visibility": if params.private { "private" } else { "public" },
    });
    if let Some(owner) = params.owner {
        let encoded = percent_encode_segment(owner);
        let ns_url = join_api_path(params.api_base, &format!("namespaces/{encoded}"));
        let ns_client = build_pinned_client(policy, &ns_url).await?;
        let ns_resp = ns_client
            .get(ns_url)
            .header("PRIVATE-TOKEN", params.token)
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        let ns_data = parse_json_response(ns_resp).await?;
        let ns_id = ns_data["id"].as_u64().ok_or(Error::Response)?;
        payload["namespace_id"] = json!(ns_id);
    }
    let url = join_api_path(params.api_base, "projects");
    let client = build_pinned_client(policy, &url).await?;
    let response = client
        .post(url)
        .header("PRIVATE-TOKEN", params.token)
        .json(&payload)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    let data = parse_json_response(response).await?;
    let clone_url = data["http_url_to_repo"].as_str().ok_or(Error::Response)?;
    let project_id = data["id"].as_u64().ok_or(Error::Response)?;
    let api_url = join_api_path(params.api_base, &format!("projects/{project_id}")).to_string();
    finish_created(
        policy,
        params.api_base,
        clone_url,
        &api_url,
        data["web_url"].as_str(),
    )
}

fn join_api_path(base: &Url, path: &str) -> Url {
    let mut url = base.clone();
    url.set_path(&format!(
        "{}/{}",
        base.path().trim_end_matches('/'),
        path.trim_start_matches('/')
    ));
    url.set_query(None);
    url.set_fragment(None);
    url
}

fn percent_encode_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

async fn parse_json_response(mut response: reqwest::Response) -> Result<Value, Error> {
    gatehouse_trace_context::note_status(response.status().as_u16());
    if !response.status().is_success() {
        return Err(match response.status() {
            StatusCode::NOT_FOUND => Error::NotFound,
            StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED => Error::Denied,
            StatusCode::CONFLICT
            | StatusCode::UNPROCESSABLE_ENTITY
            | StatusCode::METHOD_NOT_ALLOWED => Error::Conflict,
            _ => Error::Unavailable,
        });
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Unavailable)? {
        if bytes.len() + chunk.len() > 2 * 1024 * 1024 {
            return Err(Error::Response);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Response)
}
