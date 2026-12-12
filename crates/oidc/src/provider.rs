use crate::failure::discovery_error;
use crate::transport::{HttpClient, ensure_https};
use crate::{Authorization, Config, OidcError, PendingAuthorization};
use openidconnect::{
    ClientId, ClientSecret, CsrfToken, EndpointMaybeSet, EndpointNotSet, EndpointSet, IssuerUrl,
    Nonce, PkceCodeChallenge, RedirectUrl, Scope,
    core::{CoreAuthenticationFlow, CoreClient, CoreProviderMetadata},
};
use std::time::Instant;

pub(crate) type Client = CoreClient<
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;

pub struct OidcProvider {
    pub(crate) client: Client,
    pub(crate) metadata: CoreProviderMetadata,
    pub(crate) client_secret: Option<ClientSecret>,
    pub(crate) http: HttpClient,
    pub(crate) binding: (String, String, String),
}
impl OidcProvider {
    pub async fn discover(config: Config) -> Result<Self, OidcError> {
        validate_config(&config)?;
        let http = HttpClient::new(config.ca_file.as_deref())?;
        Self::discover_with_client(config, http).await
    }

    pub(crate) async fn discover_with_client(
        config: Config,
        http: HttpClient,
    ) -> Result<Self, OidcError> {
        validate_config(&config)?;
        let issuer = IssuerUrl::new(config.issuer_url.clone())
            .map_err(|_| OidcError::Invalid("issuer URL"))?;
        let metadata = CoreProviderMetadata::discover_async(issuer, &http)
            .await
            .map_err(discovery_error)?;
        ensure_https(
            metadata.authorization_endpoint().as_str(),
            true,
            "authorization endpoint",
        )?;
        ensure_https(
            metadata
                .token_endpoint()
                .ok_or(OidcError::Invalid(
                    "provider metadata has no token endpoint",
                ))?
                .as_str(),
            true,
            "token endpoint",
        )?;
        ensure_https(metadata.jwks_uri().as_str(), true, "key set URL")?;
        let client_secret = config
            .client_secret
            .map(|secret| ClientSecret::new(secret.expose_secret().to_owned()));
        let client = CoreClient::from_provider_metadata(
            metadata.clone(),
            ClientId::new(config.client_id.clone()),
            client_secret.clone(),
        )
        .set_redirect_uri(
            RedirectUrl::new(config.redirect_url.clone())
                .map_err(|_| OidcError::Invalid("redirect URL"))?,
        );
        Ok(Self {
            client,
            metadata,
            client_secret,
            http,
            binding: (config.issuer_url, config.client_id, config.redirect_url),
        })
    }

    pub fn begin(&self) -> Result<Authorization, OidcError> {
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let (url, state, nonce) = self
            .client
            .authorize_url(
                CoreAuthenticationFlow::AuthorizationCode,
                CsrfToken::new_random,
                Nonce::new_random,
            )
            .add_scope(Scope::new("email".into()))
            .set_pkce_challenge(challenge)
            .url();
        Ok(Authorization {
            url: url.into(),
            state: state.secret().clone(),
            pending: PendingAuthorization {
                nonce,
                verifier,
                binding: self.binding.clone(),
                started: Instant::now(),
            },
        })
    }
}

fn validate_config(config: &Config) -> Result<(), OidcError> {
    ensure_https(&config.issuer_url, false, "issuer URL")?;
    ensure_https(&config.redirect_url, false, "redirect URL")?;
    if config.client_id.trim().is_empty()
        || config.client_id.len() > 1024
        || config.client_id.chars().any(char::is_control)
        || config.client_secret.as_ref().is_some_and(|secret| {
            secret.expose_secret().is_empty() || secret.expose_secret().len() > 4096
        })
    {
        return Err(OidcError::Invalid("client id or secret"));
    }
    Ok(())
}
