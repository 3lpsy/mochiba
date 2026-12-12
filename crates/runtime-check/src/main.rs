//! A forge-ci bundle and image harness for the exact `gatehouse` executable. It never builds
//! the server: it starts the candidate on loopback and reports each requested case.
#![forbid(unsafe_code)]

mod cases;
mod http;
mod qualify;
mod request;
mod run;
mod server;

#[cfg(test)]
mod tests;

/// Every failure is a sentence for the gate's log.
pub(crate) type Outcome<T = ()> = Result<T, String>;

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let outcome = match arguments.as_slice() {
        [option, path] if option == "--request" => match request::Request::read(path.as_ref()) {
            Ok(request) => run::check(&request).await,
            Err(error) => Err(error),
        },
        _ => Err("usage: mochiba-runtime-check --request PATH".into()),
    };
    match outcome {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("runtime check failed: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
