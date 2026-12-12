use crate::SessionAdmission as _;
use gatehouse_wire::StartSessionEnvelope;
use mochiba_providers::ProviderLaunch as _;
use mochiba_state::{Gatehouse, Principal, ServerError};
use std::future::Future;

pub trait SessionProviderLaunch {
    fn start_with_provider(
        &self,
        actor: &Principal,
        machine: &str,
        envelope: StartSessionEnvelope,
        account_id: &str,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl SessionProviderLaunch for Gatehouse {
    async fn start_with_provider(
        &self,
        actor: &Principal,
        machine: &str,
        envelope: StartSessionEnvelope,
        account_id: &str,
    ) -> Result<(), ServerError> {
        let (envelope, credentials, binding) = self
            .resolve_provider_start(actor, envelope, account_id)
            .await?;
        self.start_configured(actor, machine, envelope, credentials, Some(binding), None)
            .await
    }
}
