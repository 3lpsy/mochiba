//! One candidate server, every requested case in order, then a clean SIGTERM stop before the
//! results file is written.
use std::fs::{DirBuilder, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

use serde_json::{Value, json};

use crate::http::Http;
use crate::request::Request;
use crate::server::{Server, restore_writable_state};
use crate::{Outcome, cases};

/// The image's user and the probe worker's: the candidate is checked as who it runs as.
pub const CONTRACT_ID: u32 = 10001;

pub struct Context<'a> {
    pub request: &'a Request,
    pub server: &'a Server,
    pub http: &'a Http,
}

pub async fn check(request: &Request) -> Outcome {
    let (uid, gid) = (
        nix::unistd::geteuid().as_raw(),
        nix::unistd::getegid().as_raw(),
    );
    if (uid, gid) != (CONTRACT_ID, CONTRACT_ID) {
        return Err(format!(
            "the candidate must run as {CONTRACT_ID}:{CONTRACT_ID}, not {uid}:{gid}"
        ));
    }
    check_current_user(request).await
}

pub(crate) async fn check_current_user(request: &Request) -> Outcome {
    let executable = request.executable();
    let info = std::fs::symlink_metadata(&executable)
        .map_err(|e| format!("{}: {e}", executable.display()))?;
    if !info.is_file() || info.mode() & 0o111 == 0 {
        return Err(format!(
            "{} is not an executable file",
            executable.display()
        ));
    }
    let state = request.work_root.join("server");
    DirBuilder::new()
        .mode(0o700)
        .create(&state)
        .map_err(|e| format!("cannot create the server state: {e}"))?;
    let outcome = serve(request, &executable, &state).await;
    restore_writable_state(&state);
    let removed =
        std::fs::remove_dir_all(&state).map_err(|e| format!("cannot remove the server state: {e}"));
    let cases = outcome?;
    removed?;
    let report = json!({"schema": 1, "cases": cases, "is_cleanup_complete": true});
    // create_new refuses a symlink or existing file at the results path.
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&request.results_path)
        .map_err(|e| format!("cannot create the result: {e}"))?;
    file.write_all(report.to_string().as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("cannot write the result: {e}"))
}

async fn serve(request: &Request, executable: &Path, state: &Path) -> Outcome<Vec<Value>> {
    let image_web = request.image_web_dir();
    let mut server = Server::start(executable, state, image_web.as_deref())?;
    let http = Http::new(&server.base)?;
    let mut passed = Vec::new();
    let mut failure = server.ready(&http).await.err();
    for case in &request.inventory {
        if failure.is_some() {
            break;
        }
        let context = Context {
            request,
            server: &server,
            http: &http,
        };
        match run_case(&context, case).await {
            Ok(()) => passed.push(json!({"id": case, "status": "passed"})),
            Err(error) => failure = Some(format!("{case}: {error}")),
        }
    }
    let stopped = server.stop().await;
    if let Some(error) = failure.or(stopped.err()) {
        let tail = server.log_tail();
        return Err(format!("{error}\n--- server log tail ---\n{tail}"));
    }
    Ok(passed)
}

async fn run_case(context: &Context<'_>, case: &str) -> Outcome {
    match case {
        "health" => cases::health(context).await,
        "ui" => cases::ui(context).await,
        "data" => cases::data(context),
        "layout" => cases::layout(context),
        "postgres" => crate::qualify::postgres(context).await,
        "runtimes" => crate::qualify::runtimes(context),
        other => Err(format!("unknown case {other}")),
    }
}
