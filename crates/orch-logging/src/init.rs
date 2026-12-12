use gatehouse_logging::{Config, Console, Error};

/// Install the orchestrator's subscriber from `ORCH_LOG`, `ORCH_LOG_FORMAT` and `ORCH_LOG_FILE`.
pub fn init(console: Console) -> Result<(), Error> {
    gatehouse_logging::init(Config {
        console,
        ..Config::from_env("ORCH")?
    })
}
