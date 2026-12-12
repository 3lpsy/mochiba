use crate::{Team, Vault, VaultError};
use gatehouse_wire::{
    ActorId, CredentialLease, EgressPlacement, EnsureValid, HarnessKind, ProfileId, SessionId,
    StartSessionEnvelope,
};
use orch_secrets::{AccessFacts, SessionCredentialScope};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    path::{Component, Path},
};

#[derive(Deserialize)]
pub(crate) struct User {
    pub enabled: bool,
    pub principal: Principal,
}
#[derive(Deserialize)]
pub(crate) struct Principal {
    pub actor_id: ActorId,
    pub is_admin: bool,
    pub profiles: BTreeSet<ProfileId>,
    #[serde(default)]
    pub targets: BTreeSet<String>,
}
#[derive(Deserialize)]
struct Session {
    id: gatehouse_wire::SessionId,
    owner_id: ActorId,
    machine_id: String,
    start: StartSessionEnvelope,
    status: String,
    #[serde(default)]
    revocation_pending: bool,
    #[serde(default)]
    egress_placement: EgressPlacement,
}
#[derive(Deserialize)]
struct Profile {
    id: ProfileId,
    enabled: bool,
    harnesses: BTreeSet<HarnessKind>,
    workspace_roots: Vec<String>,
}
#[derive(Deserialize)]
struct Machine {
    id: String,
    profile_id: ProfileId,
    expires_at: u64,
    is_revoked: bool,
    #[serde(default)]
    deployment_id: Option<String>,
    #[serde(default)]
    runtime_backend: Option<gatehouse_wire::RuntimeBackend>,
}

impl Vault {
    pub(crate) async fn user(&self, actor: ActorId) -> Result<User, VaultError> {
        actor.ensure_valid().map_err(|_| VaultError::Denied)?;
        let document = self
            .store
            .get("users", &actor.to_string())
            .await?
            .ok_or(VaultError::Denied)?;
        let user: User = serde_json::from_value(document.value)?;
        if !user.enabled || user.principal.actor_id != actor {
            return Err(VaultError::Denied);
        }
        Ok(user)
    }

    pub(crate) async fn active_teams(&self, actor: ActorId) -> Result<Vec<String>, VaultError> {
        let mut output = Vec::new();
        let mut after = None;
        loop {
            let page = self
                .store
                .list_page("teams", after.as_deref(), 1000)
                .await?;
            for document in page.documents {
                let team: Team = serde_json::from_value(document.value)?;
                if team.is_active && team.members.contains(&actor) {
                    output.push(team.id);
                }
                if output.len() > 1000 {
                    return Err(VaultError::Invalid("team membership capacity"));
                }
            }
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        Ok(output)
    }

    pub(crate) async fn facts(
        &self,
        lease: &CredentialLease,
        now: u64,
        is_preparing_allowed: bool,
    ) -> Result<(SessionCredentialScope, AccessFacts), VaultError> {
        let (scope, facts, _, _) = self
            .load_session_facts(
                lease.session_id,
                lease.actor_id,
                Some(&lease.orchestrator_id),
                now,
                is_preparing_allowed,
            )
            .await?;
        Ok((scope, facts))
    }

    pub(crate) async fn session_facts(
        &self,
        session_id: SessionId,
        actor_id: ActorId,
        now: u64,
        is_preparing_allowed: bool,
    ) -> Result<(SessionCredentialScope, AccessFacts), VaultError> {
        let (scope, facts, _, _) = self
            .load_session_facts(session_id, actor_id, None, now, is_preparing_allowed)
            .await?;
        Ok((scope, facts))
    }

    pub(crate) async fn is_egress_redemption_blocked(
        &self,
        lease: &CredentialLease,
        now: u64,
    ) -> Result<bool, VaultError> {
        let (_, _, is_jit_machine, placement) = self
            .load_session_facts(
                lease.session_id,
                lease.actor_id,
                Some(&lease.orchestrator_id),
                now,
                false,
            )
            .await?;
        Ok(is_jit_machine || placement == EgressPlacement::Gatehouse)
    }

    async fn load_session_facts(
        &self,
        session_id: SessionId,
        actor_id: ActorId,
        expected_machine_id: Option<&str>,
        now: u64,
        is_preparing_allowed: bool,
    ) -> Result<(SessionCredentialScope, AccessFacts, bool, EgressPlacement), VaultError> {
        let user = self.user(actor_id).await?;
        let document = self
            .store
            .get("sessions", &session_id.to_string())
            .await?
            .ok_or(VaultError::Denied)?;
        let session: Session = serde_json::from_value(document.value)?;
        session
            .start
            .ensure_valid()
            .map_err(|_| VaultError::Denied)?;
        if session.id != session_id
            || session.owner_id != actor_id
            || expected_machine_id.is_some_and(|machine_id| session.machine_id != machine_id)
            || session.start.actor_id != session.owner_id
            || session.start.request.owner_id != session.owner_id
            || session.start.request.session_id != session.id
            || session.revocation_pending
            || !(matches!(
                session.status.as_str(),
                "pending" | "starting" | "ready" | "running" | "waiting_for_approval"
            ) || (is_preparing_allowed && session.status == "preparing"))
        {
            return Err(VaultError::Denied);
        }
        let profile_id = session.start.request.profile_id;
        let document = self
            .store
            .get("profiles", &profile_id.to_string())
            .await?
            .ok_or(VaultError::Denied)?;
        let profile: Profile = serde_json::from_value(document.value)?;
        let machine = self
            .store
            .get("machines", &session.machine_id)
            .await?
            .ok_or(VaultError::Denied)?;
        let machine: Machine = serde_json::from_value(machine.value)?;
        if machine.id != session.machine_id
            || machine.profile_id != profile_id
            || machine.is_revoked
            || now >= machine.expires_at
        {
            return Err(VaultError::Denied);
        }
        let is_jit_machine = machine.deployment_id.is_some()
            || machine.runtime_backend == Some(gatehouse_wire::RuntimeBackend::Firemage);
        let workspace = Path::new(&session.start.request.workspace);
        let is_workspace_use_allowed = workspace.is_absolute()
            && workspace
                .components()
                .all(|part| !matches!(part, Component::ParentDir | Component::CurDir))
            && profile
                .workspace_roots
                .iter()
                .any(|root| Path::new(root).is_absolute() && workspace.starts_with(root));
        let scope = SessionCredentialScope {
            actor_id: session.owner_id,
            session_id: session.id,
            orchestrator_id: session.machine_id,
            profile_id,
            harness: session.start.request.harness,
        };
        let facts = AccessFacts {
            actor_id,
            is_actor_active: true,
            active_team_ids: self.active_teams(actor_id).await?,
            is_profile_use_allowed: profile.id == profile_id
                && profile.enabled
                && profile.harnesses.contains(&scope.harness)
                && (user.principal.is_admin || user.principal.profiles.contains(&profile_id)),
            is_workspace_use_allowed,
        };
        Ok((scope, facts, is_jit_machine, session.egress_placement))
    }
}
