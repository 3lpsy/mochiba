use clap::{Args, Subcommand};
use std::path::PathBuf;

#[derive(Args)]
pub struct ApiArgs {
    #[arg(
        long,
        env = "GATEHOUSE_API_URL",
        default_value = "http://localhost:8080",
        global = true
    )]
    pub url: String,
    /// Private local login session, bound to this server URL.
    #[arg(long, env = "GATEHOUSE_API_SESSION_FILE", global = true)]
    pub session_file: Option<PathBuf>,
    /// Use an existing bearer token stored in a private file instead of a login session.
    #[arg(
        long,
        env = "GATEHOUSE_API_TOKEN_FILE",
        global = true,
        conflicts_with = "session_file"
    )]
    pub token_file: Option<PathBuf>,
    /// Additional PEM trust root for a private HTTPS server.
    #[arg(long, global = true)]
    pub ca_cert: Option<PathBuf>,
    #[arg(long, default_value_t = 30, global = true, value_parser = clap::value_parser!(u64).range(1..=300))]
    pub timeout_seconds: u64,
    #[command(subcommand)]
    pub command: ApiCommand,
}

#[derive(Subcommand)]
pub enum ApiCommand {
    /// Sign in and save a private session file. Secret values are never command arguments.
    Login(ApiLoginArgs),
    /// Revoke the current login or token and remove its local session file.
    Logout,
    /// Show the current principal and access scope.
    Whoami,
    /// Wait for the server's health endpoint without authenticating.
    Wait {
        #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u64).range(1..=300))]
        seconds: u64,
    },
    Get(ApiRequestArgs),
    Post(ApiRequestArgs),
    Put(ApiRequestArgs),
    Patch(ApiRequestArgs),
    Delete(ApiRequestArgs),
    /// Import development credentials, providers, and accounts through the public API.
    BootstrapDev(BootstrapArgs),
}

#[derive(Args)]
pub struct ApiLoginArgs {
    #[arg(long, env = "GATEHOUSE_API_USERNAME")]
    pub username: String,
    /// Read the password from this environment variable, default `GATEHOUSE_API_PASSWORD`.
    #[arg(long, conflicts_with_all = ["password_file", "password_stdin"])]
    pub password_env: Option<String>,
    #[arg(long, conflicts_with = "password_stdin")]
    pub password_file: Option<PathBuf>,
    #[arg(long)]
    pub password_stdin: bool,
}

#[derive(Args)]
pub struct ApiRequestArgs {
    /// Absolute API path, for example /api/v1/providers. Query parameters are allowed.
    pub path: String,
    /// JSON request body. Use '-' to read standard input.
    #[arg(long)]
    pub data_file: Option<PathBuf>,
}

#[derive(Args)]
pub struct BootstrapArgs {
    /// Target an existing authorized execution profile by name or ID.
    #[arg(long, default_value = "local-development")]
    pub profile: String,
    #[arg(long, env = "GATEHOUSE_DEV_CLAUDE_AUTH_FILE")]
    pub claude_auth_file: Option<PathBuf>,
    #[arg(long, env = "GATEHOUSE_DEV_CODEX_AUTH_FILE")]
    pub codex_auth_file: Option<PathBuf>,
    /// OpenAI-compatible endpoint imported for `OpenCode` development sessions.
    #[arg(long, env = "GATEHOUSE_DEV_OPENCODE_BASE_URL")]
    pub opencode_base_url: Option<String>,
    /// JSON array of model IDs, required with a custom compatible endpoint.
    #[arg(long, env = "GATEHOUSE_DEV_OPENCODE_MODELS")]
    pub opencode_models: Option<String>,
}
