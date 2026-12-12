use std::io;

use tracing_subscriber::{EnvFilter, fmt::writer::BoxMakeWriter, prelude::*};

use crate::{Config, Console, Error, json};

/// Install console logging on the configured stream and optionally an append-only file. Call
/// once per process.
pub fn init(config: Config) -> Result<(), Error> {
    subscriber(config)?.try_init()?;
    Ok(())
}

pub fn subscriber(config: Config) -> Result<impl tracing::Subscriber + Send + Sync, Error> {
    let file = config
        .file
        .map(|path| -> Result<_, Error> {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent)?;
            }
            let mut options = std::fs::OpenOptions::new();
            options.create(true).append(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            }
            let file = options.open(path)?;
            if !file.metadata()?.is_file() {
                return Err("log path must be a regular file".into());
            }
            Ok(file)
        })
        .transpose()?;
    let writer = match config.console {
        Console::Stdout => BoxMakeWriter::new(io::stdout),
        Console::Stderr => BoxMakeWriter::new(io::stderr),
    };
    let console = if config.json {
        tracing_subscriber::fmt::layer()
            .json()
            .event_format(json::CorrelatedJson)
            .with_writer(writer)
            .boxed()
    } else {
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_target(true)
            .with_writer(writer)
            .boxed()
    };
    let file = file.map(|file| {
        if config.json {
            tracing_subscriber::fmt::layer()
                .json()
                .event_format(json::CorrelatedJson)
                .with_writer(file)
                .boxed()
        } else {
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_target(true)
                .with_writer(file)
                .boxed()
        }
    });
    Ok(tracing_subscriber::registry()
        .with(EnvFilter::try_new(config.filter)?)
        .with(console)
        .with(file))
}
