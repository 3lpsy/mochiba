//! forge-ci bundle harness for the container engines, run by the `test-engines` gate in a
//! disposable `FlanForge` Linux guest: one case per rootful engine, Docker and Podman.

mod case;
mod engine;
mod fixture;
mod request;

use engine::Engine;
use request::{Request, Results};
use std::{ffi::OsString, path::Path, process::ExitCode};

fn main() -> ExitCode {
    let arguments: Vec<OsString> = std::env::args_os().collect();
    let called = arguments
        .first()
        .and_then(|path| Path::new(path).file_name())
        .and_then(|name| name.to_str());
    if let Some(engine) = called.and_then(Engine::parse) {
        return engine::exec_rootful(engine, arguments.get(1..).unwrap_or_default());
    }
    let rest: Vec<&str> = arguments
        .iter()
        .skip(1)
        .filter_map(|value| value.to_str())
        .collect();
    match rest.as_slice() {
        ["fixture"] if arguments.len() == 2 => fixture::run(),
        ["--request", path] if arguments.len() == 3 => harness(Path::new(path)),
        _ => {
            eprintln!("usage: orch-engine-harness --request PATH");
            ExitCode::from(2)
        }
    }
}

fn harness(path: &Path) -> ExitCode {
    let request = match Request::read(path) {
        Ok(request) => request,
        Err(error) => {
            eprintln!("orch-engine-harness: {error}");
            return ExitCode::from(2);
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("orch-engine-harness: runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    // Cases run one at a time so each engine's cleanup completes before the next starts.
    let outcomes = runtime.block_on(async {
        let mut outcomes = Vec::new();
        // The request admits only known cases, so every id names an engine.
        for (id, engine) in request
            .inventory
            .iter()
            .filter_map(|id| Some((id, Engine::parse(id)?)))
        {
            outcomes.push((id.clone(), case::run(engine, &request.work_root).await));
        }
        outcomes
    });
    drop(runtime);
    let results = Results::new(&outcomes);
    if let Err(error) = results.write(&request.results_path) {
        eprintln!("orch-engine-harness: {error}");
        return ExitCode::FAILURE;
    }
    if results.is_success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests;
