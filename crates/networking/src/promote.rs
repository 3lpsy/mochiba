use crate::validation::ensure_definition;
use gatehouse_wire::{
    DestinationPattern, EgressPlacement, EgressRule, EnsureValid as _, NetworkAccess,
    NetworkPolicyDefinition, PromoteTrafficRuleRequest, SessionId,
};
use mochiba_state::{
    Gatehouse, Principal, ServerError, SessionRecord, Versioned, egress::EgressControlMessage,
};
use std::future::Future;

pub trait NetworkPromote {
    fn promote_rule_from_event(
        &self,
        actor: &Principal,
        policy_id: &str,
        expected_revision: Option<u64>,
        request: PromoteTrafficRuleRequest,
    ) -> impl Future<Output = Result<Versioned<NetworkPolicyDefinition>, ServerError>> + Send;

    fn apply_session_quick_rule(
        &self,
        actor: &Principal,
        session_id: SessionId,
        request: PromoteTrafficRuleRequest,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl NetworkPromote for Gatehouse {
    async fn promote_rule_from_event(
        &self,
        actor: &Principal,
        policy_id: &str,
        expected_revision: Option<u64>,
        request: PromoteTrafficRuleRequest,
    ) -> Result<Versioned<NetworkPolicyDefinition>, ServerError> {
        actor.ensure_admin()?;
        mochiba_state::service::ensure_name(policy_id)?;
        request.ensure_valid().map_err(|_| ServerError::Invalid)?;
        if request.policy_id != policy_id {
            return Err(ServerError::Invalid);
        }
        let apply_to_session = request.apply_to_session;
        let rule_for_live = request.rule.clone();
        let saved = {
            let _guard = self.mutation.lock().await;
            let (doc, mut policy): (_, NetworkPolicyDefinition) =
                self.document("network_policies", policy_id).await?;
            if let Some(expected) = expected_revision
                && doc.revision != expected
            {
                return Err(ServerError::Conflict);
            }
            if policy
                .rules
                .iter()
                .any(|existing| existing.id == request.rule.id)
            {
                return Err(ServerError::Conflict);
            }
            insert_before_wildcards(&mut policy.rules, request.rule);
            ensure_definition(&policy)?;
            self.save("network_policies", policy_id, Some(doc.revision), &policy)
                .await?;
            let (updated, saved): (_, NetworkPolicyDefinition) =
                self.document("network_policies", policy_id).await?;
            Versioned {
                revision: updated.revision,
                value: saved,
            }
        };
        if apply_to_session {
            push_rule_to_policy_sessions(self, policy_id, &rule_for_live).await;
        }
        Ok(saved)
    }

    async fn apply_session_quick_rule(
        &self,
        actor: &Principal,
        session_id: SessionId,
        request: PromoteTrafficRuleRequest,
    ) -> Result<(), ServerError> {
        // Live session egress deltas can alter allow/injection/proxy boundaries: admin only.
        actor.ensure_admin()?;
        session_id
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        request
            .rule
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        let (_, session): (_, SessionRecord) =
            self.document("sessions", &session_id.to_string()).await?;
        if matches!(
            session.status.as_str(),
            "completed" | "failed" | "stopped" | "reconciliation_required"
        ) {
            return Err(ServerError::Conflict);
        }
        if self
            .egress_sessions
            .apply_rule_delta(session_id, request.rule.clone())
            .await?
        {
            return Ok(());
        }
        if !self.egress_control.send(
            &session.machine_id,
            EgressControlMessage::SessionNetworkDelta {
                session_id,
                rule: Box::new(request.rule),
            },
        ) {
            return Err(ServerError::Unavailable);
        }
        Ok(())
    }
}

async fn push_rule_to_policy_sessions(server: &Gatehouse, policy_id: &str, rule: &EgressRule) {
    let mut after = None;
    loop {
        let Ok(page) = server
            .store
            .list_page("sessions", after.as_deref(), 200)
            .await
        else {
            break;
        };
        for doc in page.documents {
            let Ok(session) = serde_json::from_value::<SessionRecord>(doc.value) else {
                continue;
            };
            if matches!(
                session.status.as_str(),
                "completed" | "failed" | "stopped" | "reconciliation_required"
            ) {
                continue;
            }
            let matches_policy = matches!(
                &session.start.request.options.runtime.network,
                NetworkAccess::Policy { id, .. } if id == policy_id
            );
            if !matches_policy {
                continue;
            }
            if server
                .egress_sessions
                .apply_rule_delta(session.id, rule.clone())
                .await
                .unwrap_or(false)
            {
                continue;
            }
            if session.egress_placement == EgressPlacement::Orchestrator {
                let _ = server.egress_control.send(
                    &session.machine_id,
                    EgressControlMessage::SessionNetworkDelta {
                        session_id: session.id,
                        rule: Box::new(rule.clone()),
                    },
                );
            }
        }
        after = page.next;
        if after.is_none() {
            break;
        }
    }
}

fn insert_before_wildcards(rules: &mut Vec<EgressRule>, rule: EgressRule) {
    let idx = rules
        .iter()
        .position(is_wildcard_catch_all)
        .unwrap_or(rules.len());
    rules.insert(idx, rule);
}

fn is_wildcard_catch_all(rule: &EgressRule) -> bool {
    matches!(
        &rule.matcher.destination,
        DestinationPattern::Subdomains { .. } | DestinationPattern::Cidr { prefix: 0, .. }
    )
}
