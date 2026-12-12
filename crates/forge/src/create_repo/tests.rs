use super::*;
use crate::{Error, ForgeKind, ssrf::OutboundHttpPolicy};
use axum::{Router, extract::Request, response::IntoResponse, routing::any};
use serde_json::json;
use url::Url;

#[test]
fn validates_repo_segments_and_host_affinity() {
    assert!(is_valid_repo_segment("my-repo_1.0"));
    for bad in ["", ".", "..", "../evil", "a/b", "a%2fb", "foo\\bar", "a b"] {
        assert!(!is_valid_repo_segment(bad), "expected {bad:?} rejected");
    }
    let gh_api = Url::parse("https://api.github.com").unwrap();
    let gh_clone = Url::parse("https://github.com/org/repo.git").unwrap();
    let evil_clone = Url::parse("https://evil.example/org/repo.git").unwrap();
    assert!(is_clone_host_affinity_valid(&gh_api, &gh_clone));
    assert!(!is_clone_host_affinity_valid(&gh_api, &evil_clone));

    let bb_api = Url::parse("https://api.bitbucket.org/2.0").unwrap();
    let bb_clone = Url::parse("https://bitbucket.org/org/repo.git").unwrap();
    assert!(is_clone_host_affinity_valid(&bb_api, &bb_clone));

    let fj_api = Url::parse("https://forge.example/api/v1").unwrap();
    let fj_clone = Url::parse("https://forge.example/org/repo.git").unwrap();
    assert!(is_clone_host_affinity_valid(&fj_api, &fj_clone));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn create_repo_enforces_clone_api_and_web_url_safety() {
    let app = Router::new().fallback(any(|req: Request| async move {
        let path = req.uri().path().to_owned();
        let host = req.headers()["host"].to_str().unwrap().to_owned();
        if path.contains("/evil-clone/user/repos") {
            return axum::Json(json!({
                "clone_url": "https://other.example/org/repo.git",
                "url": format!("https://{host}/api/v1/repos/org/repo"),
                "html_url": format!("https://{host}/org/repo")
            }))
            .into_response();
        }
        if path.contains("/evil-api/user/repos") {
            return axum::Json(json!({
                "clone_url": format!("https://{host}/org/repo.git"),
                "url": "https://attacker.example/steal",
                "html_url": format!("https://{host}/org/repo")
            }))
            .into_response();
        }
        if path.contains("/xss-web/user/repos") {
            return axum::Json(json!({
                "clone_url": format!("https://{host}/org/repo.git"),
                "url": format!("https://{host}/api/v1/repos/org/repo"),
                "html_url": "javascript:alert(1)"
            }))
            .into_response();
        }
        if path.starts_with("/gl/namespaces/") {
            return axum::Json(json!({"id": 42})).into_response();
        }
        if path == "/gl/projects" {
            return axum::Json(json!({
                "id": 99,
                "http_url_to_repo": format!("https://{host}/team/demo.git"),
                "web_url": format!("https://{host}/team/demo")
            }))
            .into_response();
        }
        axum::http::StatusCode::NOT_FOUND.into_response()
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let policy = OutboundHttpPolicy::for_local_http_test();
    for suffix in ["evil-clone", "evil-api"] {
        let base = Url::parse(&format!("http://{addr}/{suffix}")).unwrap();
        let err = create_remote_repository(
            &policy,
            CreateRepoParams {
                kind: ForgeKind::Github,
                api_base: &base,
                token: "tok",
                api_username: None,
                owner: None,
                name: "demo",
                description: None,
                private: true,
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(err, Error::Response), "expected {suffix} rejected");
    }

    // javascript: web_url must be dropped to None while valid clone/api still succeed.
    let xss_base = Url::parse(&format!("http://{addr}/xss-web")).unwrap();
    let sanitized = create_remote_repository(
        &policy,
        CreateRepoParams {
            kind: ForgeKind::Github,
            api_base: &xss_base,
            token: "tok",
            api_username: None,
            owner: None,
            name: "demo",
            description: None,
            private: true,
        },
    )
    .await
    .unwrap();
    assert_eq!(sanitized.web_url, None);

    let gl_base = Url::parse(&format!("http://{addr}/gl")).unwrap();
    let created = create_remote_repository(
        &policy,
        CreateRepoParams {
            kind: ForgeKind::Gitlab,
            api_base: &gl_base,
            token: "tok",
            api_username: None,
            owner: Some("team.ops"),
            name: "demo",
            description: Some("hello"),
            private: true,
        },
    )
    .await
    .unwrap();
    assert_eq!(created.clone_url, format!("https://{addr}/team/demo.git"));
    assert_eq!(created.api_url, format!("http://{addr}/gl/projects/99"));
    assert_eq!(
        created.web_url.as_deref(),
        Some(format!("https://{addr}/team/demo").as_str())
    );
    task.abort();
}
