use crate::NetworkCatalog as _;
pub use gatehouse_wire::SimulatePolicyRequest;
use gatehouse_wire::{EgressSimulateResult, EnsureValid as _, NetworkPolicyMode, ServiceProtocol};
use mochiba_state::{Gatehouse, Principal, ServerError};
use orch_network::{PolicyDecision, PolicyEvaluator};
use serde::{Deserialize, Serialize};
use std::{future::Future, net::IpAddr};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewRequest {
    pub expected_revision: u64,
    pub host: String,
    pub addresses: Vec<IpAddr>,
    pub port: u16,
    pub protocol: ServiceProtocol,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewDecision {
    Allow,
    Deny,
    Prompt,
}

#[derive(Debug, Serialize)]
pub struct PreviewResult {
    pub allowed: bool,
    pub decision: PreviewDecision,
    pub reason: &'static str,
}

pub trait NetworkPreview {
    fn preview_network_policy(
        &self,
        actor: &Principal,
        id: &str,
        request: PreviewRequest,
    ) -> impl Future<Output = Result<PreviewResult, ServerError>> + Send;

    fn simulate_network_policy(
        &self,
        actor: &Principal,
        input: SimulatePolicyRequest,
    ) -> impl Future<Output = Result<EgressSimulateResult, ServerError>> + Send;
}

impl NetworkPreview for Gatehouse {
    async fn preview_network_policy(
        &self,
        actor: &Principal,
        id: &str,
        request: PreviewRequest,
    ) -> Result<PreviewResult, ServerError> {
        let policy = self.network_policy(actor, id).await?;
        if policy.revision != request.expected_revision {
            return Err(ServerError::Conflict);
        }
        super::validation::ensure_destination(&request.host, request.port, request.protocol)?;
        if request.addresses.is_empty() || request.addresses.len() > 64 {
            return Err(ServerError::Invalid);
        }
        if let Ok(address) = request.host.parse::<IpAddr>()
            && request
                .addresses
                .iter()
                .any(|candidate| *candidate != address)
        {
            return Err(ServerError::Invalid);
        }
        if !policy.value.enabled {
            return Ok(PreviewResult {
                allowed: false,
                decision: PreviewDecision::Deny,
                reason: "Policy is disabled. No connection was attempted.",
            });
        }
        let resolved = policy.value.resolve(policy.revision);
        let evaluator = PolicyEvaluator::new(resolved.clone()).map_err(|_| ServerError::Invalid)?;
        let decision = evaluator.evaluate(
            &request.host,
            &request.addresses,
            request.port,
            request.protocol,
        );
        Ok(match decision {
            PolicyDecision::Allow => {
                let mut explicit_only = resolved;
                explicit_only.mode = NetworkPolicyMode::DefaultDeny;
                let matched_explicit = PolicyEvaluator::new(explicit_only).is_ok_and(|strict| {
                    strict.evaluate(
                        &request.host,
                        &request.addresses,
                        request.port,
                        request.protocol,
                    ) == PolicyDecision::Allow
                });
                PreviewResult {
                    allowed: true,
                    decision: PreviewDecision::Allow,
                    reason: if matched_explicit {
                        "Allowed by an explicit allow rule for the supplied addresses. This is a simulation, not a connection or access grant."
                    } else {
                        "Allowed by default-allow mode for these public addresses. This is a simulation, not a connection or access grant."
                    },
                }
            }
            PolicyDecision::Prompt => PreviewResult {
                allowed: false,
                decision: PreviewDecision::Prompt,
                reason: "Unmatched public destination. In prompt mode, the session pauses and asks the user to allow once, allow for the session, or deny.",
            },
            PolicyDecision::Deny => PreviewResult {
                allowed: false,
                decision: PreviewDecision::Deny,
                reason: "Denied by these rules or private IP protection for the supplied addresses. No connection was attempted.",
            },
        })
    }

    async fn simulate_network_policy(
        &self,
        actor: &Principal,
        input: SimulatePolicyRequest,
    ) -> Result<EgressSimulateResult, ServerError> {
        input
            .request
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        let policy = match (input.policy_id, input.draft) {
            (Some(policy_id), None) => {
                let stored = self.network_policy(actor, &policy_id).await?;
                if !stored.value.enabled {
                    return Err(ServerError::Forbidden);
                }
                if let Some(expected) = input.expected_revision
                    && stored.revision != expected
                {
                    return Err(ServerError::Conflict);
                }
                stored.value.resolve(stored.revision)
            }
            (None, Some(draft)) => {
                actor.ensure_admin()?;
                super::validation::ensure_definition(&draft)?;
                draft.resolve(1)
            }
            _ => return Err(ServerError::Invalid),
        };
        let compiled =
            mochiba_egress_engine::compile_policy(policy).map_err(|_| ServerError::Invalid)?;
        Ok(mochiba_egress_engine::simulate_policy(
            &compiled,
            &input.request,
        ))
    }
}
