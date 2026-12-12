use crate::ServerConfig;
use gatehouse_store::StoreError;
use mochiba_notification_delivery::NotificationWorker;
use mochiba_source_control::GitAccess;
use mochiba_state::{Gatehouse, ServerError};
use mochiba_workspaces::WorkspaceArtifactsConfiguration;
use std::{fmt::Display, sync::Arc};

/// The steps that can stop the server before it listens; the name is what the log carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartStep {
    Configuration,
    IdentityAuthority,
    DatabaseConnect,
    Migrations,
    VaultKey,
    PreResealCopy,
    CredentialReseal,
    SecretProviders,
    Notifications,
    Voice,
    BrowserTelemetry,
    Forges,
    WorkspaceGit,
    RemoteAssets,
    Attachments,
    BrowserOrigin,
    WebPush,
    EditorOrigin,
    PreviewOrigin,
    WorkerTemplates,
    OidcDiscovery,
    Bootstrap,
    Seed,
    MachineTls,
}

impl StartStep {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Configuration => "configuration",
            Self::IdentityAuthority => "identity authority",
            Self::DatabaseConnect => "database connect",
            Self::Migrations => "migrations",
            Self::VaultKey => "vault key",
            Self::PreResealCopy => "pre-reseal database copy",
            Self::CredentialReseal => "credential reseal",
            Self::SecretProviders => "secret providers",
            Self::Notifications => "notifications",
            Self::Voice => "voice",
            Self::BrowserTelemetry => "browser telemetry",
            Self::Forges => "forge connections",
            Self::WorkspaceGit => "workspace git origins",
            Self::RemoteAssets => "remote assets",
            Self::Attachments => "session attachments store",
            Self::BrowserOrigin => "browser origin",
            Self::WebPush => "browser web push",
            Self::EditorOrigin => "editor origin",
            Self::PreviewOrigin => "preview origin",
            Self::WorkerTemplates => "worker templates",
            Self::OidcDiscovery => "OIDC discovery",
            Self::Bootstrap => "bootstrap",
            Self::Seed => "seed",
            Self::MachineTls => "machine TLS",
        }
    }

    pub(crate) const fn of_store(error: &StoreError) -> Self {
        match error {
            StoreError::Migration(_) => Self::Migrations,
            _ => Self::DatabaseConnect,
        }
    }

    /// For `inspect_err`: the one place a start failure is logged, with its step and cause.
    pub(crate) fn failed<E: Display>(self) -> impl Fn(&E) {
        move |error| tracing::error!(step = self.as_str(), %error, "server start failed")
    }
}

/// Everything read from the environment and the origins, each named when it stops the start.
pub(crate) fn settings(
    server: Gatehouse,
    vault: gatehouse_vault::Vault,
    config: &ServerConfig,
) -> Result<Gatehouse, ServerError> {
    let vault = vault
        .with_provider_env()
        .inspect_err(StartStep::SecretProviders.failed())?;
    let git_outbound_policy =
        mochiba_forge::OutboundHttpPolicy::from_env("MOCHIBA_GIT_ALLOWED_HOSTS")
            .map_err(|_| ServerError::Invalid)
            .inspect_err(StartStep::Forges.failed())?;
    let notification_http_policy =
        notifications::NotificationHttpPolicy::from_env("MOCHIBA_NOTIFICATIONS_ALLOWED_HOSTS")
            .map_err(|_| ServerError::Invalid)
            .inspect_err(StartStep::Notifications.failed())?;
    let mut server = server
        .with_vault(Arc::new(vault))
        .with_git_outbound_policy(git_outbound_policy)
        .with_notification_http_policy(notification_http_policy)
        .with_notifications_env()
        .inspect_err(StartStep::Notifications.failed())?
        .with_voice_config(
            config.voice.tts.as_ref(),
            config.voice.is_conversation_mode_enabled,
        )
        .inspect_err(StartStep::Voice.failed())?
        .with_rum_env()
        .inspect_err(StartStep::BrowserTelemetry.failed())?
        .with_forges_env()
        .inspect_err(StartStep::Forges.failed())?
        .with_workspace_git_env(&config.data_dir)
        .inspect_err(StartStep::WorkspaceGit.failed())?
        .with_remote_assets_env()
        .inspect_err(StartStep::RemoteAssets.failed())?;
    let attachments = Arc::new(
        mochiba_state::attachments::AttachmentStore::new(config.data_dir.join("attachments"))
            .inspect_err(StartStep::Attachments.failed())?,
    );
    server = server.with_attachments(attachments);
    if let Some(origin) = &config.browser_origin {
        server = server
            .with_browser_origin(origin)
            .inspect_err(StartStep::BrowserOrigin.failed())?;
    }
    server = server
        .with_web_push_dir(&config.data_dir)
        .inspect_err(StartStep::WebPush.failed())?;
    if let Some(origin) = &config.editor_origin {
        server = server
            .with_editor_origin(origin)
            .inspect_err(StartStep::EditorOrigin.failed())?;
    }
    if let Some(origin) = &config.preview_origin {
        server = server
            .with_preview_origin(origin)
            .inspect_err(StartStep::PreviewOrigin.failed())?;
    }
    Ok(server)
}
