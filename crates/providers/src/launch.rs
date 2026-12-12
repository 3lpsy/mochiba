use super::{Provider, SessionProvider};
use crate::ProviderService as _;
use gatehouse_wire::{CredentialPurpose, StartSessionEnvelope};
use mochiba_state::{Gatehouse, Principal, ServerError};
use std::future::Future;

pub trait ProviderLaunch {
    fn resolve_provider_start(
        &self,
        actor: &Principal,
        envelope: StartSessionEnvelope,
        account_id: &str,
    ) -> impl Future<
        Output = Result<
            (
                StartSessionEnvelope,
                Vec<gatehouse_vault::LeaseRequest>,
                SessionProvider,
            ),
            ServerError,
        >,
    > + Send;
    fn provider_model(
        &self,
        actor: &Principal,
        session: &mochiba_state::SessionRecord,
        model: &str,
    ) -> impl Future<Output = Result<String, ServerError>> + Send;
    fn ensure_session_binding(
        &self,
        session: &str,
        binding: Option<&SessionProvider>,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn ensure_provider_revision(
        &self,
        binding: &SessionProvider,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl ProviderLaunch for Gatehouse {
    async fn resolve_provider_start(
        &self,
        actor: &Principal,
        mut envelope: StartSessionEnvelope,
        account_id: &str,
    ) -> Result<
        (
            StartSessionEnvelope,
            Vec<gatehouse_vault::LeaseRequest>,
            SessionProvider,
        ),
        ServerError,
    > {
        let account = self.visible_provider_account(actor, account_id).await?;
        let (document, provider): (_, Provider) = self
            .document("providers", &account.value.provider_id)
            .await?;
        if !account.value.enabled
            || !provider.enabled
            || !account
                .value
                .allowed_profiles
                .contains(&envelope.request.profile_id)
            || !provider.is_harness_supported(envelope.request.harness)
        {
            return Err(ServerError::Forbidden);
        }
        let name = provider
            .environment_for(envelope.request.harness)
            .ok_or(ServerError::Invalid)?;
        let credential = self
            .vault()?
            .get_usable(super::service::access(actor), &account.value.credential_id)
            .await?;
        provider.ensure_credential(&credential.metadata, true)?;
        if !credential
            .metadata
            .allowed_profiles
            .contains(&envelope.request.profile_id)
            || !credential
                .metadata
                .allowed_environment_names
                .iter()
                .any(|allowed| allowed == name)
            || !credential.metadata.is_active
            || !credential
                .metadata
                .allowed_harnesses
                .contains(&envelope.request.harness)
        {
            return Err(ServerError::Forbidden);
        }
        let (purpose, recipient) = provider.kind.delivery().ok_or(ServerError::Invalid)?;
        let delivery = credential
            .metadata
            .allowed_deliveries
            .iter()
            .find(|value| {
                value.purpose == purpose
                    && (purpose != CredentialPurpose::HarnessAuthFile
                        || value.recipient == recipient)
            })
            .ok_or(ServerError::Forbidden)?;
        envelope.request.options.provider_id =
            (envelope.request.harness == gatehouse_wire::HarnessKind::OpenCode).then(|| {
                provider
                    .provider_id_for(envelope.request.harness)
                    .to_owned()
            });
        if envelope.request.options.model.is_none()
            && (!provider.endpoints.is_empty() || provider.endpoint.is_some())
        {
            envelope.request.options.model = Some(
                provider
                    .models
                    .first()
                    .ok_or(ServerError::Invalid)?
                    .id
                    .clone(),
            );
        }
        if let Some(model) = &envelope.request.options.model {
            envelope.request.options.model =
                Some(provider.model_for_harness(envelope.request.harness, model)?);
        }
        if provider.kind == super::ProviderKind::Bedrock && provider.bedrock.is_none() {
            return Err(ServerError::Invalid);
        }
        envelope.request.options.provider_endpoint =
            provider.endpoint_for(envelope.request.harness);
        envelope.request.options.provider_bedrock = provider.bedrock.clone();
        let credentials = vec![gatehouse_vault::LeaseRequest {
            credential_id: account.value.credential_id,
            session_id: envelope.request.session_id,
            environment_name: name.into(),
            purpose,
            recipient: delivery.recipient.clone(),
            ttl_seconds: 300,
        }];
        let binding = SessionProvider {
            account_id: account_id.into(),
            account_revision: account.revision,
            provider_id: provider.id,
            provider_revision: document.revision,
            account_label: Some(account.value.label),
            provider_kind: Some(provider.kind),
        };
        Ok((envelope, credentials, binding))
    }
    async fn provider_model(
        &self,
        actor: &Principal,
        session: &mochiba_state::SessionRecord,
        model: &str,
    ) -> Result<String, ServerError> {
        let Some(document) = self
            .store
            .get("session_providers", &session.id.to_string())
            .await?
        else {
            return Ok(model.to_owned());
        };
        let binding: SessionProvider =
            serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
        let account = self
            .visible_provider_account(actor, &binding.account_id)
            .await?;
        let (_, provider): (_, Provider) = self.document("providers", &binding.provider_id).await?;
        if !account.value.enabled
            || !provider.enabled
            || account.value.provider_id != binding.provider_id
        {
            return Err(ServerError::Forbidden);
        }
        let profile = session.start.request.profile_id;
        let harness = session.start.request.harness;
        let credential = self
            .vault()?
            .get(super::service::access(actor), &account.value.credential_id)
            .await?;
        if !account.value.allowed_profiles.contains(&profile)
            || !credential.metadata.is_active
            || !credential.metadata.allowed_profiles.contains(&profile)
            || !credential.metadata.allowed_harnesses.contains(&harness)
            || !provider.is_harness_supported(harness)
            || (!session
                .credential_requests
                .iter()
                .any(|request| request.credential_id == account.value.credential_id)
                && !session
                    .egress_credential_ids
                    .iter()
                    .any(|id| id == &account.value.credential_id))
        {
            return Err(ServerError::Forbidden);
        }
        provider.ensure_credential(&credential.metadata, true)?;
        provider.model_for_harness(harness, model)
    }
    async fn ensure_session_binding(
        &self,
        session: &str,
        binding: Option<&SessionProvider>,
    ) -> Result<(), ServerError> {
        if let Some(binding) = binding {
            self.ensure_provider_revision(binding).await?;
        }
        if let Some(document) = self.store.get("session_providers", session).await? {
            let prior: SessionProvider =
                serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
            if binding != Some(&prior) {
                return Err(ServerError::Conflict);
            }
        } else if binding.is_some() && self.store.get("sessions", session).await?.is_some() {
            return Err(ServerError::Conflict);
        }
        Ok(())
    }
    async fn ensure_provider_revision(&self, binding: &SessionProvider) -> Result<(), ServerError> {
        for (kind, id, revision) in [
            ("providers", &binding.provider_id, binding.provider_revision),
            (
                "provider_accounts",
                &binding.account_id,
                binding.account_revision,
            ),
        ] {
            let document = self
                .store
                .get(kind, id)
                .await?
                .ok_or(ServerError::Forbidden)?;
            if document.revision != revision {
                return Err(ServerError::Conflict);
            }
        }
        Ok(())
    }
}
