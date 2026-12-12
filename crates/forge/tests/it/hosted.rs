use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
};
use gatehouse_wire::{ActorId, ForgeAction, ProfileId};
use mochiba_forge::{Connection, Error, Registry};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::Mutex;

const HEAD: &str = "1122334455667788990011223344556677889900";
const BASE: &str = "0011223344556677889900112233445566778899";
const REVIEWER: &str = "00000000-0000-4000-8000-000000000002";

#[derive(Clone)]
struct Fixture {
    host: &'static str,
    calls: Arc<Mutex<Vec<(String, Uri, Value)>>>,
}
impl Fixture {
    fn pr(&self) -> Value {
        match self.host {
            "bitbucket" => {
                json!({"id":17,"title":"Review parser","source":{"commit":{"hash":HEAD},"branch":{"name":"topic"}},"destination":{"commit":{"hash":BASE},"branch":{"name":"main"}},"links":{"html":{"href":"https://forge.example/team/parser/pullrequests/17"}}})
            }
            "azure" => {
                json!({"pullRequestId":17,"title":"Review parser","sourceRefName":"refs/heads/topic","targetRefName":"refs/heads/main","lastMergeSourceCommit":{"commitId":HEAD},"lastMergeTargetCommit":{"commitId":BASE}})
            }
            "gitlab" => {
                json!({"iid":17,"title":"Review parser","sha":HEAD,"source_branch":"topic","target_branch":"main","web_url":"https://forge.example/team/parser/-/merge_requests/17"})
            }
            _ => {
                json!({"number":17,"title":"Review parser","head":{"sha":HEAD,"ref":"topic"},"base":{"ref":"main"},"html_url":"https://forge.example/team/parser/pull/17"})
            }
        }
    }
    fn collection(&self) -> &str {
        match self.host {
            "bitbucket" | "azure" => "pullrequests",
            "gitlab" => "merge_requests",
            _ => "pulls",
        }
    }
}
async fn reply(State(f): State<Fixture>, request: Request<Body>) -> Response {
    let (parts, body) = request.into_parts();
    let body = to_bytes(body, 20_000).await.unwrap();
    let sent: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    assert!(parts.headers.contains_key(if f.host == "gitlab" {
        "private-token"
    } else {
        "authorization"
    }));
    if f.host == "azure" {
        assert!(
            parts
                .uri
                .query()
                .unwrap_or_default()
                .contains("api-version=7.1")
        );
    }
    let verb = parts.method.as_str();
    let path = parts.uri.path().trim_start_matches("/project/").to_owned();
    let coll = f.collection();
    f.calls
        .lock()
        .await
        .push((verb.into(), parts.uri.clone(), sent.clone()));
    let result = match (verb, path.as_str()) {
        ("GET", p) if p == coll => match f.host {
            "azure" => json!({"value":[f.pr()]}),
            "bitbucket" => json!({"values":[f.pr()]}),
            _ => json!([f.pr()]),
        },
        ("GET", p) if p == format!("{coll}/17") => f.pr(),
        ("GET","pulls/17/files") if f.host=="forgejo"=>json!([{"filename":"parser.rs","status":"modified"}]),
        ("GET","pulls/17.diff") if f.host=="forgejo"=>return "diff --git a/parser.rs b/parser.rs\n--- a/parser.rs\n+++ b/parser.rs\n@@ -1 +1 @@\n-old\n+new".into_response(),
        ("GET", p) if p.ends_with("/files") => {
            json!([{"filename":"parser.rs","patch":"@@ -1 +1 @@\n-old\n+new"}])
        }
        ("GET", p) if p.ends_with("/diffs") => {
            json!([{"new_path":"parser.rs","diff":"@@ -1 +1 @@\n-old\n+new"}])
        }
        ("GET", "diffs/commits") => {
            json!({"commonCommit":BASE,"changes":[{"item":{"gitObjectType":"blob","path":"/parser.rs"}}]})
        }
        ("GET", "items") => {
            json!({"content":if parts.uri.query().unwrap().contains(HEAD){"new\n"}else{"old\n"}})
        }
        ("GET", p) if p.starts_with("diffstat/") => {
            json!({"values":[{"new":{"path":"parser.rs"}}]})
        }
        ("GET", p) if p.starts_with("diff/") => return "@@ -1 +1 @@\n-old\n+new".into_response(),
        ("POST" | "PUT" | "PATCH", _) => json!({}),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    axum::Json(result).into_response()
}
async fn host(host: &'static str) {
    let state = Fixture {
        host,
        calls: Arc::default(),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = Router::new().fallback(reply).with_state(state.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let actor = ActorId::new();
    let profile = ProfileId::new();
    let repo = "https://forge.example/team/parser";
    let secret = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(secret.path(), "fixture").unwrap();
    let grant = json!({"kind":host,"repository":repo,"api":"https://forge.example/project","profile":profile,"actor":actor,"permissions":["read","review","open","merge"],"api_token_file":secret.path(),"reviewer_id":REVIEWER});
    let registry = Registry::parse(&serde_json::to_vec(&[grant]).unwrap()).unwrap();
    let mut connection: Connection = registry.connection(actor, profile, repo).unwrap().clone();
    connection.api = Some(format!("http://{address}/project").parse().unwrap());
    let list = connection.pulls(1).await.unwrap();
    assert_eq!(list.items[0].number, 17);
    assert_eq!(list.items[0].head_branch, "topic");
    let review = connection
        .review(17, HEAD, 1, Some("parser.rs"))
        .await
        .unwrap();
    assert!(review.files[0].patch.as_ref().unwrap().contains("+new"));
    connection
        .act(&ForgeAction::Open {
            head: "topic".into(),
            base: "main".into(),
            title: "Review parser".into(),
            body: String::new(),
        })
        .await
        .unwrap();
    connection
        .act(&ForgeAction::Comment {
            number: 17,
            head: HEAD.into(),
            body: "Looks good".into(),
        })
        .await
        .unwrap();
    connection
        .act(&ForgeAction::Approve {
            number: 17,
            head: HEAD.into(),
        })
        .await
        .unwrap();
    connection
        .act(&ForgeAction::Merge {
            number: 17,
            head: HEAD.into(),
        })
        .await
        .unwrap();
    assert!(matches!(
        connection
            .act(&ForgeAction::Merge {
                number: 17,
                head: BASE.into()
            })
            .await,
        Err(Error::Conflict)
    ));
    assert!(matches!(
        connection
            .act(&ForgeAction::Push {
                head: HEAD.into(),
                branch: "topic".into()
            })
            .await,
        Err(Error::Denied)
    ));
    let calls = state.calls.lock().await;
    let writes = calls.iter().filter(|v| v.0 != "GET").collect::<Vec<_>>();
    assert_eq!(writes.len(), 4);
    let (method, uri, payload) = writes[3];
    match host {
        "azure" => {
            assert_eq!(method, "PATCH");
            assert_eq!(payload["lastMergeSourceCommit"]["commitId"], HEAD);
            assert_eq!(writes[2].2["vote"], 10);
        }
        "bitbucket" => {
            assert_eq!(uri.path(), "/project/pullrequests/17/merge");
            assert_eq!(payload["close_source_branch"], false);
        }
        "forgejo" => assert_eq!(payload["head_commit_id"], HEAD),
        _ => assert_eq!(payload["sha"], HEAD),
    }
    server.abort();
}
#[tokio::test]
async fn adapters_review_and_ship_only_the_selected_repository() {
    for name in ["github", "gitlab", "forgejo", "bitbucket", "azure"] {
        host(name).await;
    }
}
