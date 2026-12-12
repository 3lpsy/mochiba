//! Fixture mode, run as uid 10001 inside the container: the shell checks the original test ran
//! (`test ! -w /`, no engine socket, echo one stdin line), with no shell in the image.

use std::{
    io::{BufRead, Write},
    os::unix::fs::FileTypeExt,
    process::ExitCode,
};

const PROBE: &str = "/.engine-fixture-write-probe";
const SOCKETS: [&str; 2] = ["/var/run/docker.sock", "/run/podman/podman.sock"];

pub fn run() -> ExitCode {
    match check() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("engine fixture: {error}");
            ExitCode::FAILURE
        }
    }
}

fn check() -> Result<(), String> {
    if std::fs::File::create(PROBE).is_ok() {
        let _ = std::fs::remove_file(PROBE);
        return Err("the root filesystem is writable".into());
    }
    for socket in SOCKETS {
        if std::fs::metadata(socket).is_ok_and(|info| info.file_type().is_socket()) {
            return Err(format!("{socket} reached the container"));
        }
    }
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|error| format!("read stdin: {error}"))?;
    let answer = line
        .strip_suffix('\n')
        .ok_or("stdin closed before a full line")?;
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(answer.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|error| format!("write stdout: {error}"))
}
