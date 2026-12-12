use crate::failure::discovery_error;
use crate::provider::Client;
use crate::{
    ExchangeFailure, ExternalIdentity, OidcError, OidcProvider, PendingAuthorization, Refusal,
};
use openidconnect::{
    AccessTokenHash, AuthorizationCode, ClientId, OAuth2TokenResponse, RedirectUrl, TokenResponse,
    core::{CoreClient, CoreJsonWebKeySet},
};
use std::time::Duration;

impl OidcProvider {
    /// Every refusal names its reason for the server's log; the caller answers them all alike.
    pub async fn finish(
        &self,
        code: &str,
        pending: PendingAuthorization,
    ) -> Result<ExternalIdentity, OidcError> {
        if code.is_empty() || code.len() > 4096 || code.chars().any(char::is_control) {
            return Err(Refusal::Code.into());
        }
        if pending.binding != self.binding {
            return Err(Refusal::Binding.into());
        }
        if pending.started.elapsed() >= Duration::from_mins(10) {
            return Err(Refusal::Expired.into());
        }
        let client = self.refreshed_client().await?;
        let response = client
            .exchange_code(AuthorizationCode::new(code.to_owned()))
            .map_err(|_| OidcError::Invalid("provider metadata has no token endpoint"))?
            .set_pkce_verifier(pending.verifier)
            .request_async(&self.http)
            .await
            .map_err(|error| Refusal::TokenExchange(ExchangeFailure::new(error, code)))?;
        let token = response.id_token().ok_or(Refusal::MissingIdToken)?;
        // Providers add their own audiences beside the client's (Zitadel adds the project); the
        // client's must still be present, and the authorized-party check below binds the token to it.
        let verifier = client
            .id_token_verifier()
            .set_other_audience_verifier_fn(|_| true);
        let claims = token
            .claims(&verifier, &pending.nonce)
            .map_err(|error| Refusal::IdToken(error.into()))?;
        if claims
            .authorized_party()
            .is_some_and(|party| party.as_str() != self.binding.1)
            || (claims.audiences().len() > 1 && claims.authorized_party().is_none())
        {
            return Err(Refusal::AuthorizedParty.into());
        }
        if let Some(expected) = claims.access_token_hash() {
            let actual = AccessTokenHash::from_token(
                response.access_token(),
                token.signing_alg().map_err(|_| Refusal::AccessTokenHash)?,
                token
                    .signing_key(&verifier)
                    .map_err(|_| Refusal::AccessTokenHash)?,
            )
            .map_err(|_| Refusal::AccessTokenHash)?;
            if &actual != expected {
                return Err(Refusal::AccessTokenHash.into());
            }
        }
        let subject = claims.subject().as_str();
        if subject.is_empty() || subject.len() > 255 || subject.chars().any(char::is_control) {
            return Err(Refusal::Subject.into());
        }
        let verified_email = claims
            .email()
            .filter(|_| claims.email_verified() == Some(true))
            .map(|email| email.as_str().to_owned())
            .filter(|email| email.len() <= 320 && !email.chars().any(char::is_control));
        Ok(ExternalIdentity {
            issuer: self.binding.0.clone(),
            subject: subject.to_owned(),
            verified_email,
        })
    }

    async fn refreshed_client(&self) -> Result<Client, OidcError> {
        // Fetch current public keys before consuming the one-use authorization code.
        let keys = CoreJsonWebKeySet::fetch_async(self.metadata.jwks_uri(), &self.http)
            .await
            .map_err(discovery_error)?;
        Ok(CoreClient::from_provider_metadata(
            self.metadata.clone().set_jwks(keys),
            ClientId::new(self.binding.1.clone()),
            self.client_secret.clone(),
        )
        .set_redirect_uri(
            RedirectUrl::new(self.binding.2.clone())
                .map_err(|_| OidcError::Invalid("redirect URL"))?,
        ))
    }
}
