use std::{net::SocketAddr, path::PathBuf};

/// Every flag has an environment form, so a deployment sets them without a shell wrapper.
/// Secrets are only ever named by file.
#[derive(clap::Args)]
pub struct ServerArgs {
    /// JSON file containing the operator's on-demand worker templates.
    #[arg(long, env = "GATEHOUSE_WORKER_TEMPLATES")]
    pub worker_templates: Option<PathBuf>,
    /// TOML file of records applied at every start (docs/SEEDING.md).
    #[arg(long, env = "GATEHOUSE_SEED_FILE")]
    pub seed_file: Option<PathBuf>,
    #[arg(long, env = "GATEHOUSE_PUBLIC_DIR")]
    pub public_dir: Option<PathBuf>,
    #[arg(long, env = "GATEHOUSE_BROWSER_ORIGIN")]
    pub browser_origin: Option<String>,
    #[arg(long, env = "GATEHOUSE_EDITOR_ADDRESS", requires = "editor_origin")]
    pub editor_address: Option<SocketAddr>,
    #[arg(long, env = "GATEHOUSE_EDITOR_ORIGIN", requires_all = ["editor_address", "browser_origin"])]
    pub editor_origin: Option<String>,
    #[arg(long, env = "GATEHOUSE_PREVIEW_ADDRESS", requires = "preview_origin")]
    pub preview_address: Option<SocketAddr>,
    #[arg(long, env = "GATEHOUSE_PREVIEW_ORIGIN", requires_all = ["preview_address", "browser_origin"])]
    pub preview_origin: Option<String>,
    #[arg(long, env = "GATEHOUSE_DATABASE_URL_FILE")]
    pub database_url_file: PathBuf,
    /// Run a SQLite database in WAL mode instead of on its rollback journal.
    #[arg(long, env = "GATEHOUSE_DB_WAL", default_value_t = false, action = clap::ArgAction::Set)]
    pub db_wal: bool,
    #[arg(long, env = "GATEHOUSE_DATA_DIR")]
    pub data_dir: PathBuf,
    /// Keep a consistent copy of a SQLite database at `<data-dir>/backups/gatehouse.db`.
    #[arg(long, env = "GATEHOUSE_BACKUP_ENABLED", default_value_t = false, action = clap::ArgAction::Set)]
    pub backup_enabled: bool,
    /// Seconds between copies, from one minute to thirty days.
    #[arg(
        long,
        env = "GATEHOUSE_BACKUP_INTERVAL_SECS",
        default_value_t = 86_400,
        value_parser = clap::value_parser!(u64).range(60..=2_592_000)
    )]
    pub backup_interval_secs: u64,
    #[arg(long, env = "GATEHOUSE_BOOTSTRAP_ACTOR")]
    pub bootstrap_actor: String,
    #[arg(long, env = "GATEHOUSE_BOOTSTRAP_TOKEN_FILE")]
    pub bootstrap_token_file: PathBuf,
    #[arg(long, env = "GATEHOUSE_HTTP_ADDRESS", default_value = "127.0.0.1:8080")]
    pub http_address: SocketAddr,
    #[arg(long, env = "GATEHOUSE_GRPC_ADDRESS", default_value = "0.0.0.0:8443")]
    pub grpc_address: SocketAddr,
    #[arg(long, env = "GATEHOUSE_TLS_CERTIFICATE")]
    pub tls_certificate: PathBuf,
    #[arg(long, env = "GATEHOUSE_TLS_PRIVATE_KEY")]
    pub tls_private_key: PathBuf,
    #[arg(long, env = "GATEHOUSE_LOCAL_LOGIN", default_value_t = true, action = clap::ArgAction::Set)]
    pub local_login: bool,
    #[arg(long, env = "GATEHOUSE_OIDC_ISSUER", requires_all = ["oidc_client_id", "oidc_redirect_url"])]
    pub oidc_issuer: Option<String>,
    #[arg(long, env = "GATEHOUSE_OIDC_CLIENT_ID", requires = "oidc_issuer")]
    pub oidc_client_id: Option<String>,
    #[arg(long, env = "GATEHOUSE_OIDC_REDIRECT_URL", requires = "oidc_issuer")]
    pub oidc_redirect_url: Option<String>,
    #[arg(
        long,
        env = "GATEHOUSE_OIDC_CLIENT_SECRET_FILE",
        requires = "oidc_issuer"
    )]
    pub oidc_client_secret_file: Option<PathBuf>,
    /// Optional PEM CA bundle trusted for HTTPS requests to the OIDC issuer.
    #[arg(long, env = "GATEHOUSE_OIDC_CA_FILE", requires = "oidc_issuer")]
    pub oidc_ca_file: Option<PathBuf>,
    #[command(flatten)]
    pub voice: VoiceServerArgs,
}

/// Voice synthesis and conversation mode CLI flags for `gatehouse server run`.
#[derive(clap::Args)]
pub struct VoiceServerArgs {
    /// OpenAI-compatible `/v1/audio/speech` endpoint for server-side TTS.
    #[arg(long, env = "GATEHOUSE_VOICE_TTS_URL")]
    pub voice_tts_url: Option<String>,
    /// Allow plaintext loopback (`http://localhost|127.0.0.1|[::1]`) TTS URLs for local dev.
    #[arg(
        long,
        env = "GATEHOUSE_VOICE_TTS_ALLOW_LOOPBACK",
        default_value_t = false,
        action = clap::ArgAction::Set,
        requires = "voice_tts_url"
    )]
    pub voice_tts_allow_loopback: bool,
    /// Optional absolute path to a bearer token file re-read per TTS request.
    #[arg(
        long,
        env = "GATEHOUSE_VOICE_TTS_TOKEN_FILE",
        requires = "voice_tts_url"
    )]
    pub voice_tts_token_file: Option<PathBuf>,
    /// Model identifier forwarded to the TTS endpoint (default `tts-1`).
    #[arg(long, env = "GATEHOUSE_VOICE_TTS_MODEL", requires = "voice_tts_url")]
    pub voice_tts_model: Option<String>,
    /// Default TTS voice name (must appear in `--voice-tts-voices` when both are set).
    #[arg(
        long,
        env = "GATEHOUSE_VOICE_TTS_DEFAULT_VOICE",
        requires = "voice_tts_url"
    )]
    pub voice_tts_default_voice: Option<String>,
    /// Comma-separated allowlist of up to 64 TTS voice names.
    #[arg(long, env = "GATEHOUSE_VOICE_TTS_VOICES", requires = "voice_tts_url")]
    pub voice_tts_voices: Option<String>,
    /// Default TTS audio format (`mp3`, `opus`, `wav`, or `webm`).
    #[arg(long, env = "GATEHOUSE_VOICE_TTS_FORMAT", requires = "voice_tts_url")]
    pub voice_tts_format: Option<String>,
    /// Enable hands-free voice conversation mode in the browser workbench.
    #[arg(
        long,
        env = "GATEHOUSE_VOICE_CONVERSATION_MODE",
        default_value_t = true,
        action = clap::ArgAction::Set
    )]
    pub voice_conversation_mode: bool,
}
