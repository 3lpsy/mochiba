use super::Editor;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

// A credential-free stand-in for code-server: records its launch, echoes one request per
// connection on its socket, and on `exit` leaves a detached child behind and stops.
#[test]
#[ignore = "entered only by the editor test's wrapper"]
fn mock_editor() {
    let Ok(arguments) = std::env::var("ORCH_EDITOR_MOCK_ARGS") else {
        return;
    };
    let arguments: Vec<&str> = arguments.split(' ').collect();
    let socket = arguments[arguments.iter().position(|a| *a == "--socket").unwrap() + 1];
    let environment: serde_json::Map<String, serde_json::Value> = std::env::vars()
        // The wrapper's shell adds its own working-directory and nesting variables.
        .filter(|(key, _)| {
            !["ORCH_EDITOR_MOCK_ARGS", "PWD", "OLDPWD", "SHLVL", "_"].contains(&key.as_str())
        })
        .map(|(key, value)| (key, value.into()))
        .collect();
    let launch = serde_json::json!({"cwd": std::env::current_dir().unwrap(), "env": environment, "args": arguments});
    std::fs::write("editor-launch.json", launch.to_string()).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
    for peer in listener.incoming() {
        let mut peer = peer.unwrap();
        let mut data = vec![0; 65536];
        let size = peer.read(&mut data).unwrap();
        if &data[..size] == b"exit" {
            let child = std::process::Command::new("/bin/sleep")
                .arg("60")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            std::fs::write("editor-child.pid", child.id().to_string()).unwrap();
            std::process::exit(0);
        }
        peer.write_all(&data[..size]).unwrap();
    }
}

#[tokio::test]
async fn editor_uses_exact_workspace_private_home_and_supervised_socket() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path().join("worktree");
    std::fs::create_dir(&workspace).unwrap();
    // The editor is this test binary re-entered as `mock_editor`; the wrapper hands it the
    // editor's arguments and the directory the editor started in.
    let executable = directory.path().join("mock-editor");
    std::fs::write(
        &executable,
        format!(
            "#!/bin/sh\nORCH_EDITOR_MOCK_ARGS=\"$*\" exec '{}' --exact tests::mock_editor --ignored --test-threads=1\n",
            std::env::current_exe().unwrap().display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut editor = Editor::launch_with(
        executable.to_str().unwrap(),
        &workspace,
        &orch_runtime::RuntimeIdentity::Current,
    )
    .await
    .unwrap();
    let launch: serde_json::Value =
        serde_json::from_slice(&std::fs::read(workspace.join("editor-launch.json")).unwrap())
            .unwrap();
    assert_eq!(launch["cwd"], workspace.to_str().unwrap());
    let env = launch["env"].as_object().unwrap();
    assert!(env.keys().all(|key| {
        [
            "HOME",
            "XDG_CONFIG_HOME",
            "LANG",
            "LC_CTYPE",
            "PATH",
            "VSCODE_SKIP_BUILTIN_EXTENSIONS",
        ]
        .contains(&key.as_str())
    }));
    assert_eq!(env["VSCODE_SKIP_BUILTIN_EXTENSIONS"], "GitHub.copilot-chat");
    let home = std::path::PathBuf::from(env["HOME"].as_str().unwrap());
    assert_ne!(home, workspace);
    assert_eq!(
        std::fs::metadata(&home).unwrap().permissions().mode() & 0o077,
        0
    );
    let mut stream = editor.connect().await.unwrap();
    stream.write_all(b"HTTP and websocket bytes").await.unwrap();
    let mut output = Vec::new();
    stream.read_to_end(&mut output).await.unwrap();
    assert_eq!(output, b"HTTP and websocket bytes");
    assert!(editor.is_running().unwrap());
    let mut crash = editor.connect().await.unwrap();
    crash.write_all(b"exit").await.unwrap();
    for _ in 0..40 {
        if !editor.is_running().unwrap() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(!editor.is_running().unwrap());
    let child = std::fs::read_to_string(workspace.join("editor-child.pid")).unwrap();
    editor.close().await.unwrap();
    for _ in 0..40 {
        let status = std::fs::read_to_string(format!("/proc/{child}/status")).unwrap_or_default();
        if status.is_empty() || status.contains("State:\tZ") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let status = std::fs::read_to_string(format!("/proc/{child}/status")).unwrap_or_default();
    assert!(status.is_empty() || status.contains("State:\tZ"));
    assert!(editor.connect().await.is_err());
    drop(editor);
    assert!(!home.exists());
    let mut restarted = Editor::launch_with(
        executable.to_str().unwrap(),
        &workspace,
        &orch_runtime::RuntimeIdentity::Current,
    )
    .await
    .unwrap();
    assert!(restarted.is_running().unwrap());
    restarted.close().await.unwrap();
}

#[tokio::test]
async fn editor_rejects_invalid_workspace_and_foreign_identity() {
    assert!(
        Editor::launch_with(
            "/bin/false",
            std::path::Path::new("relative"),
            &orch_runtime::RuntimeIdentity::Current
        )
        .await
        .is_err()
    );
    assert!(
        Editor::launch_with(
            "/bin/false",
            std::path::Path::new("/tmp"),
            &orch_runtime::RuntimeIdentity::Unix {
                uid: 123,
                gid: 123,
                supplementary_groups: vec![]
            }
        )
        .await
        .is_err()
    );
}
