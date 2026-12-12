use orch_config::ConfigError;
use orch_core::CoreError;
use orch_driver::DriverError;
use orch_runtime::RuntimeError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum OrchestratorError {
    #[error("{0}")]
    Config(#[from] ConfigError),
    #[error("{0}")]
    Core(#[from] CoreError),
    #[error("{0}")]
    Driver(#[from] DriverError),
    #[error("{0}")]
    Runtime(#[from] RuntimeError),
    #[error("standalone request is invalid: {0}")]
    Standalone(String),
    #[error("could not encode standalone output: {0}")]
    Output(#[from] serde_json::Error),
}
