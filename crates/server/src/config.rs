use std::{net::SocketAddr, path::PathBuf};

pub struct ServerConfig {
    pub worker_templates: Option<PathBuf>,
    pub seed_file: Option<PathBuf>,
    pub public_dir: Option<PathBuf>,
    pub browser_origin: Option<String>,
    pub editor_address: Option<SocketAddr>,
    pub editor_origin: Option<String>,
    pub preview_address: Option<SocketAddr>,
    pub preview_origin: Option<String>,
    pub database_url: String,
    /// SQLite only: WAL instead of the rollback journal.
    pub is_wal_enabled: bool,
    /// SQLite only: keep a consistent copy under the data directory, this often.
    pub backup_interval_secs: Option<u64>,
    pub data_dir: PathBuf,
    pub bootstrap_actor: gatehouse_wire::ActorId,
    pub bootstrap_token: String,
    pub http_address: SocketAddr,
    pub grpc_address: SocketAddr,
    pub certificate_pem: Vec<u8>,
    pub private_key_pem: Vec<u8>,
    pub oidc: Option<gatehouse_oidc::Config>,
    pub is_local_login_enabled: bool,
    pub is_tracing_enabled: bool,
    pub voice: crate::VoiceServerConfig,
}

/// The first listener or data-directory rule the configuration breaks.
pub(crate) fn configuration_fault(config: &ServerConfig) -> Option<&'static str> {
    if !config.http_address.ip().is_loopback() {
        Some("the HTTP listener must bind a loopback address")
    } else if !config.data_dir.is_absolute() {
        Some("the data directory must be an absolute path")
    } else if config.editor_address.is_some() != config.editor_origin.is_some() {
        Some("the editor listener and the editor origin must be set together")
    } else if config
        .editor_address
        .is_some_and(|address| !address.ip().is_loopback())
    {
        Some("the editor listener must bind a loopback address")
    } else if config.editor_address.is_some() && config.browser_origin.is_none() {
        Some("the editor listener needs the browser origin")
    } else if config.preview_address.is_some() != config.preview_origin.is_some() {
        Some("the preview listener and the preview origin must be set together")
    } else if config
        .preview_address
        .is_some_and(|address| !address.ip().is_loopback())
    {
        Some("the preview listener must bind a loopback address")
    } else if config.preview_address.is_some() && config.browser_origin.is_none() {
        Some("the preview listener needs the browser origin")
    } else if !config.database_url.starts_with("sqlite:")
        && (config.is_wal_enabled || config.backup_interval_secs.is_some())
    {
        Some("WAL and the database copy need a SQLite database")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{ServerConfig, configuration_fault};
    use std::{
        net::{IpAddr, Ipv4Addr, SocketAddr},
        path::PathBuf,
    };

    fn sample_config() -> ServerConfig {
        ServerConfig {
            worker_templates: None,
            seed_file: None,
            public_dir: None,
            browser_origin: Some("http://localhost:8080".into()),
            editor_address: None,
            editor_origin: None,
            preview_address: None,
            preview_origin: None,
            database_url: "sqlite::memory:".into(),
            is_wal_enabled: false,
            backup_interval_secs: None,
            data_dir: PathBuf::from("/tmp/gatehouse-test"),
            bootstrap_actor: gatehouse_wire::ActorId::new(),
            bootstrap_token: "token".into(),
            http_address: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080),
            grpc_address: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9443),
            certificate_pem: Vec::new(),
            private_key_pem: Vec::new(),
            oidc: None,
            is_local_login_enabled: true,
            is_tracing_enabled: false,
            voice: crate::VoiceServerConfig::default(),
        }
    }

    #[test]
    fn preview_flags_require_pair_loopback_and_browser_origin() {
        let mut only_address = sample_config();
        only_address.preview_address = Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8082));
        assert_eq!(
            configuration_fault(&only_address),
            Some("the preview listener and the preview origin must be set together")
        );

        let mut only_origin = sample_config();
        only_origin.preview_origin = Some("http://localhost:8082".into());
        assert_eq!(
            configuration_fault(&only_origin),
            Some("the preview listener and the preview origin must be set together")
        );

        let mut non_loopback = sample_config();
        non_loopback.preview_address =
            Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 8082));
        non_loopback.preview_origin = Some("http://localhost:8082".into());
        assert_eq!(
            configuration_fault(&non_loopback),
            Some("the preview listener must bind a loopback address")
        );

        let mut missing_browser_origin = sample_config();
        missing_browser_origin.browser_origin = None;
        missing_browser_origin.preview_address =
            Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8082));
        missing_browser_origin.preview_origin = Some("http://localhost:8082".into());
        assert_eq!(
            configuration_fault(&missing_browser_origin),
            Some("the preview listener needs the browser origin")
        );

        let mut valid = sample_config();
        valid.preview_address = Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8082));
        valid.preview_origin = Some("http://localhost:8082".into());
        assert_eq!(configuration_fault(&valid), None);
    }
}
