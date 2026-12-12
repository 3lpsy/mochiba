use crate::{Access, Team, TeamRecord, Vault, VaultError, audit::AuditEntry};
use gatehouse_store::Change;
use gatehouse_wire::{ActorId, CredentialAuditAction, CredentialAuditTargetKind};
use std::collections::BTreeSet;

impl Vault {
    pub async fn create_team(&self, access: Access, team: Team) -> Result<TeamRecord, VaultError> {
        let _guard = self.lock.lock().await;
        self.ensure_admin(access).await?;
        team.ensure_valid()?;
        for member in &team.members {
            self.user(*member).await?;
        }
        let saved = self.save_team(team, None).await?;
        self.record_audit(AuditEntry {
            actor_user_id: access.actor_id,
            action: CredentialAuditAction::TeamCreated,
            target_kind: CredentialAuditTargetKind::Team,
            target_id: saved.team.id.clone(),
            grant_id: None,
            session_id: None,
            detail: format!(
                "members={} active={}",
                saved.team.members.len(),
                saved.team.is_active
            ),
        })
        .await?;
        Ok(saved)
    }

    pub async fn update_team(
        &self,
        access: Access,
        team: Team,
        expected_revision: u64,
    ) -> Result<TeamRecord, VaultError> {
        let _guard = self.lock.lock().await;
        self.ensure_admin(access).await?;
        team.ensure_valid()?;
        let current = self.team(access, &team.id).await?;
        if current.revision != expected_revision {
            return Err(VaultError::Conflict);
        }
        for member in &team.members {
            self.user(*member).await?;
        }
        let saved = self.save_team(team, Some(expected_revision)).await?;
        self.record_audit(AuditEntry {
            actor_user_id: access.actor_id,
            action: CredentialAuditAction::TeamUpdated,
            target_kind: CredentialAuditTargetKind::Team,
            target_id: saved.team.id.clone(),
            grant_id: None,
            session_id: None,
            detail: format!(
                "members={} active={}",
                saved.team.members.len(),
                saved.team.is_active
            ),
        })
        .await?;
        self.notify_team_credentials_revoked(&saved.team.id, "team_updated")
            .await;
        Ok(saved)
    }

    pub async fn set_members(
        &self,
        access: Access,
        id: &str,
        members: BTreeSet<ActorId>,
        expected_revision: u64,
    ) -> Result<TeamRecord, VaultError> {
        let _guard = self.lock.lock().await;
        self.ensure_admin(access).await?;
        let record = self.team(access, id).await?;
        if record.revision != expected_revision {
            return Err(VaultError::Conflict);
        }
        let team = Team {
            members,
            ..record.team
        };
        team.ensure_valid()?;
        for member in &team.members {
            self.user(*member).await?;
        }
        let saved = self.save_team(team, Some(record.revision)).await?;
        self.record_audit(AuditEntry {
            actor_user_id: access.actor_id,
            action: CredentialAuditAction::TeamMembersChanged,
            target_kind: CredentialAuditTargetKind::Team,
            target_id: saved.team.id.clone(),
            grant_id: None,
            session_id: None,
            detail: format!("members={}", saved.team.members.len()),
        })
        .await?;
        self.notify_team_credentials_revoked(&saved.team.id, "team_members_changed")
            .await;
        Ok(saved)
    }

    pub async fn team(&self, access: Access, id: &str) -> Result<TeamRecord, VaultError> {
        crate::validation::ensure_id(id)?;
        let user = self.user(access.actor_id).await?;
        let document = self
            .store
            .get("teams", id)
            .await?
            .ok_or(VaultError::Missing)?;
        let team: Team = serde_json::from_value(document.value)?;
        if !(team.members.contains(&access.actor_id) || access.is_admin && user.principal.is_admin)
        {
            return Err(VaultError::Denied);
        }
        Ok(TeamRecord {
            revision: document.revision,
            team,
        })
    }

    pub async fn teams(&self, access: Access) -> Result<Vec<TeamRecord>, VaultError> {
        let user = self.user(access.actor_id).await?;
        let mut after = None;
        let mut output = Vec::new();
        loop {
            let page = self
                .store
                .list_page("teams", after.as_deref(), 1000)
                .await?;
            for document in page.documents {
                let team: Team = serde_json::from_value(document.value)?;
                if (access.is_admin && user.principal.is_admin)
                    || team.members.contains(&access.actor_id)
                {
                    output.push(TeamRecord {
                        revision: document.revision,
                        team,
                    });
                }
                if output.len() > 1000 {
                    return Err(VaultError::Invalid("team listing capacity"));
                }
            }
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        Ok(output)
    }

    async fn notify_team_credentials_revoked(&self, team_id: &str, reason: &str) {
        let mut after = None;
        loop {
            let Ok(page) = self
                .store
                .list_page("credentials", after.as_deref(), 200)
                .await
            else {
                break;
            };
            for document in page.documents {
                let Ok(stored) =
                    serde_json::from_value::<crate::model::StoredCredential>(document.value)
                else {
                    continue;
                };
                if stored.policy().grants.iter().any(|grant| {
                    matches!(
                        &grant.subject,
                        gatehouse_wire::CredentialSubject::Team(id) if id == team_id
                    )
                }) {
                    self.notify_revocation(&stored.policy().metadata.id, reason);
                }
            }
            after = page.next;
            if after.is_none() {
                break;
            }
        }
    }

    async fn save_team(
        &self,
        team: Team,
        expected_revision: Option<u64>,
    ) -> Result<TeamRecord, VaultError> {
        let result = self
            .store
            .apply(vec![Change {
                kind: "teams".into(),
                id: team.id.clone(),
                expected_revision,
                value: Some(serde_json::to_value(&team)?),
            }])
            .await?;
        Ok(TeamRecord {
            revision: result[0].revision.ok_or(VaultError::Conflict)?,
            team,
        })
    }
}
