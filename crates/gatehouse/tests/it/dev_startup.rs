use serde_json::{Value, json};
use std::time::Duration;

#[tokio::test]
async fn dev_cli_serves_ui_and_registers_real_mtls_worker_without_manual_certificates() {
    ensure_startup(false).await;
}

#[tokio::test]
async fn separate_worker_enrolls_over_mtls_and_restarts_with_persisted_identity() {
    ensure_startup(true).await;
}

async fn ensure_startup(remote: bool) {
    let directory = tempfile::tempdir().unwrap();
    let public = directory.path().join("public");
    std::fs::create_dir(&public).unwrap();
    std::fs::write(
        public.join("index.html"),
        "<!doctype html><title>Development fixture</title>",
    )
    .unwrap();
    let http_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = http_listener.local_addr().unwrap().port();
    let origin = format!("http://localhost:{port}");
    let grpc_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let grpc_port = grpc_listener.local_addr().unwrap().port();
    drop((http_listener, grpc_listener));
    let mut child = spawn_dev(
        directory.path(),
        &public,
        &origin,
        port,
        remote.then_some(grpc_port),
    );
    let mut worker = remote.then(|| spawn_worker(directory.path()));
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        assert!(
            child.try_wait().unwrap().is_none(),
            "development process exited before readiness"
        );
        if client.get(format!("{origin}/health")).send().await.is_ok() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "development startup timed out"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    ensure_public_ui(&client, &origin).await;
    let cookie = login(&client, &origin).await;
    let missing_events =
        format!("{origin}/api/v1/sessions/00000000-0000-4000-8000-000000000001/events");
    for (credential, expected) in [(None, 401), (Some(cookie.as_str()), 404)] {
        let mut request = client.get(&missing_events);
        if let Some(cookie) = credential {
            request = request.header("cookie", cookie);
        }
        assert_eq!(request.send().await.unwrap().status().as_u16(), expected);
    }
    loop {
        let catalog: Value = client
            .get(format!("{origin}/api/v1/catalog/machines"))
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if catalog["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["value"]["last_heartbeat"].as_u64().unwrap_or(0) > 0)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "development worker did not authenticate"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if let Some(worker) = &mut worker {
        ensure_sigterm_shutdown(worker).await;
        let identity_path = directory
            .path()
            .join("worker/worker-identity/identity.json");
        let identity = std::fs::read(&identity_path).unwrap();
        *worker = spawn_worker(directory.path());
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(worker.try_wait().unwrap().is_none());
        assert_eq!(identity, std::fs::read(identity_path).unwrap());
        ensure_sigterm_shutdown(worker).await;
        assert!(!directory.path().join("state/worker-identity").exists());
        assert!(!directory.path().join("worker/gatehouse.db").exists());
    }
    ensure_sigterm_shutdown(&mut child).await;
    ensure_logs(directory.path(), remote, &cookie);
}

fn spawn_dev(
    directory: &std::path::Path,
    public: &std::path::Path,
    origin: &str,
    port: u16,
    remote_port: Option<u16>,
) -> tokio::process::Child {
    let mut process = tokio::process::Command::new(env!("CARGO_BIN_EXE_gatehouse"));
    process.args([
        "server",
        "dev",
        "--editor-address",
        "127.0.0.1:0",
        "--preview-address",
        "127.0.0.1:0",
        "--address",
        &format!("127.0.0.1:{port}"),
        "--grpc-address",
        &format!("127.0.0.1:{}", remote_port.unwrap_or(0)),
        "--browser-origin",
        origin,
    ]);
    if let Some(port) = remote_port {
        process
            .arg("--remote-worker-dir")
            .arg(directory.join("bootstrap"))
            .arg("--worker-endpoint")
            .arg(format!("https://localhost:{port}"));
    }
    process.arg("--data-dir").arg(directory.join("state"));
    process.arg("--workspace").arg(directory.join("workspace"));
    process.arg("--public-dir").arg(public);
    process
        .env("GATEHOUSE_DEV_USERNAME", "development-user")
        .env("GATEHOUSE_DEV_PASSWORD", "mock-password-long")
        .env("GATEHOUSE_LOG", "debug")
        .env("GATEHOUSE_LOG_FILE", directory.join("gatehouse.log"));
    process
        .stdout(log_output(directory, "gatehouse.stdout"))
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    process.spawn().unwrap()
}

async fn ensure_sigterm_shutdown(child: &mut tokio::process::Child) {
    let status = tokio::process::Command::new("kill")
        .arg("-TERM")
        .arg(child.id().unwrap().to_string())
        .status()
        .await
        .unwrap();
    assert!(status.success());
    let status = tokio::time::timeout(Duration::from_secs(12), child.wait())
        .await
        .expect("development shutdown exceeded Compose grace period")
        .unwrap();
    assert!(
        status.success(),
        "SIGTERM must exit through graceful shutdown: {status}"
    );
}

fn spawn_worker(directory: &std::path::Path) -> tokio::process::Child {
    tokio::process::Command::new(env!("CARGO_BIN_EXE_gatehouse"))
        .args(["orch", "dev-worker"])
        .arg("--bootstrap-dir")
        .arg(directory.join("bootstrap"))
        .arg("--data-dir")
        .arg(directory.join("worker"))
        .arg("--workspace")
        .arg(directory.join("workspace"))
        .env("ORCH_LOG", "debug")
        .env("ORCH_LOG_FILE", directory.join("worker.log"))
        .stdout(log_output(directory, "worker.stdout"))
        .stderr(std::process::Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

async fn login(client: &reqwest::Client, origin: &str) -> String {
    let rejected = client
        .post(format!(
            "{origin}/api/v1/browser/login?secret=mock-query-secret"
        ))
        .header("origin", origin.replace("localhost", "127.0.0.1"))
        .header("cookie", "unrelated=mock-cookie-secret")
        .json(&json!({"username":"development-user","password":"mock-password-long"}))
        .send()
        .await
        .unwrap();
    assert_eq!(rejected.status(), reqwest::StatusCode::FORBIDDEN);
    let response = client
        .post(format!("{origin}/api/v1/browser/login"))
        .header("origin", origin)
        .json(&json!({"username":"development-user","password":"mock-password-long"}))
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success());
    response
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}

fn log_output(directory: &std::path::Path, name: &str) -> std::fs::File {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(directory.join(name))
        .unwrap()
}

fn ensure_logs(directory: &std::path::Path, remote: bool, cookie: &str) {
    for name in ["gatehouse.stdout", "gatehouse.log"] {
        let text = std::fs::read_to_string(directory.join(name)).unwrap();
        assert!(
            text.contains("origin_mismatch"),
            "missing login rejection reason in {name}"
        );
        let completions: Vec<_> = text
            .lines()
            .filter(|line| {
                line.contains("/api/v1/sessions/{id}/events") && line.contains("request completed")
            })
            .collect();
        assert_eq!(
            completions.len(),
            2,
            "missing or duplicate request completion in {name}"
        );
        assert!(completions.iter().all(|line| line.contains("DEBUG")));
        assert!(!text.lines().any(|line| line.contains("request rejected")
            && line.contains("/api/v1/sessions/{id}/events")));
        for secret in [
            "mock-password-long",
            "mock-query-secret",
            "mock-cookie-secret",
            cookie,
        ] {
            assert!(!text.contains(secret), "request secret leaked to {name}");
        }
    }
    if remote {
        for name in ["worker.stdout", "worker.log"] {
            let text = std::fs::read_to_string(directory.join(name)).unwrap();
            assert!(!text.is_empty(), "missing worker diagnostics in {name}");
        }
    }
}

async fn ensure_public_ui(client: &reqwest::Client, origin: &str) {
    let response = client.get(origin).send().await.unwrap();
    assert_eq!(
        response.headers()["cache-control"],
        "no-cache, max-age=0, must-revalidate"
    );
    assert!(
        client
            .get(origin)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap()
            .contains("Development fixture")
    );
}
