use super::model::{Enrollment, MintEnrollment};
use gatehouse_identity::MachineIdentity;
use mochiba_agent_tools_store::AgentToolTokens as _;
use mochiba_guards::MachineAccess as _;
use mochiba_state::{Gatehouse, Machine, Principal, Profile, ServerError};
use mochiba_state::{change, digest, ensure_name, now};
use orch_control::{EnrollmentResponse, EnrollmentRpcRequest};

pub trait EnrollmentService {
    fn mint_enrollment(
        &self,
        actor: &Principal,
        request: MintEnrollment,
    ) -> impl Future<Output = Result<String, ServerError>> + Send;
    fn prepare_machine_enrollment(
        &self,
        request: MintEnrollment,
        deployment_id: Option<String>,
    ) -> impl Future<Output = Result<(String, Enrollment), ServerError>> + Send;
    fn enroll(
        &self,
        request: &EnrollmentRpcRequest,
    ) -> impl Future<Output = Result<EnrollmentResponse, ServerError>> + Send;
    fn approve_enrollment(
        &self,
        actor: &Principal,
        id: &str,
    ) -> impl Future<Output = Result<EnrollmentResponse, ServerError>> + Send;
    fn revoke_machine(
        &self,
        actor: &Principal,
        id: &str,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl EnrollmentService for Gatehouse {
    async fn mint_enrollment(
        &self,
        actor: &Principal,
        request: MintEnrollment,
    ) -> Result<String, ServerError> {
        actor.ensure_admin()?;
        let (token, enrollment) = self.prepare_machine_enrollment(request, None).await?;
        self.save("enrollments", &digest(token.as_bytes()), None, &enrollment)
            .await?;
        Ok(token)
    }

    async fn prepare_machine_enrollment(
        &self,
        request: MintEnrollment,
        deployment_id: Option<String>,
    ) -> Result<(String, Enrollment), ServerError> {
        ensure_name(&request.machine_name)?;
        let (_, profile): (_, Profile) = self
            .document("profiles", &request.profile_id.to_string())
            .await?;
        if !profile.enabled {
            return Err(ServerError::Forbidden);
        }
        let token = gatehouse_identity::EnrollmentToken::mint()
            .map_err(|_| ServerError::Unavailable)?
            .expose_secret()
            .to_owned();
        let enrollment = Enrollment {
            machine_id: gatehouse_wire::RequestId::new().to_string(),
            machine_name: request.machine_name,
            profile_id: request.profile_id,
            deployment_id,
            expires_at: now() + 600,
            requires_approval: request.requires_approval,
            approved: !request.requires_approval,
            csr: None,
            certificate: None,
        };
        Ok((token, enrollment))
    }

    async fn enroll(
        &self,
        request: &EnrollmentRpcRequest,
    ) -> Result<EnrollmentResponse, ServerError> {
        if request.bootstrap_token.len() < 32
            || request.bootstrap_token.len() > 256
            || request.certificate_request_pem.len() > 16384
        {
            return Err(ServerError::Invalid);
        }
        let _guard = self.mutation.lock().await;
        let id = digest(request.bootstrap_token.as_bytes());
        let (doc, mut enrollment): (_, Enrollment) = self
            .document("enrollments", &id)
            .await
            .map_err(|_| ServerError::Unauthenticated)?;
        self.ensure_worker_access(enrollment.deployment_id.as_deref(), None)
            .await?;
        if enrollment.expires_at <= now() || enrollment.machine_name != request.machine_name {
            return Err(ServerError::Unauthenticated);
        }
        let csr = String::from_utf8(request.certificate_request_pem.clone())
            .map_err(|_| ServerError::Invalid)?;
        if enrollment
            .csr
            .as_ref()
            .is_some_and(|existing| existing != &csr)
        {
            return Err(ServerError::Conflict);
        }
        if enrollment.csr.is_none() {
            // Verify possession before reserving this one-use enrollment identity.
            self.authority
                .issue_client(
                    &csr,
                    MachineIdentity {
                        orchestrator_id: enrollment
                            .machine_id
                            .parse()
                            .map_err(|_| ServerError::Invalid)?,
                        profile_id: enrollment.profile_id,
                    },
                    now(),
                    std::time::Duration::from_mins(15),
                )
                .map_err(|_| ServerError::Invalid)?;
            enrollment.csr = Some(csr);
        }
        complete_enrollment(self, &id, doc.revision, enrollment).await
    }

    async fn approve_enrollment(
        &self,
        actor: &Principal,
        id: &str,
    ) -> Result<EnrollmentResponse, ServerError> {
        actor.ensure_admin()?;
        let _guard = self.mutation.lock().await;
        let (doc, mut enrollment): (_, Enrollment) = self.document("enrollments", id).await?;
        if enrollment.expires_at <= now() || enrollment.csr.is_none() {
            return Err(ServerError::Conflict);
        }
        enrollment.approved = true;
        complete_enrollment(self, id, doc.revision, enrollment).await
    }

    async fn revoke_machine(&self, actor: &Principal, id: &str) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        let (doc, mut machine): (_, Machine) = self.document("machines", id).await?;
        machine.is_revoked = true;
        machine.is_draining = true;
        self.save("machines", id, Some(doc.revision), &machine)
            .await?;
        let _ = self.revoke_machine_tool_tokens(id).await;
        Ok(())
    }
}

async fn complete_enrollment(
    server: &Gatehouse,
    id: &str,
    revision: u64,
    mut enrollment: Enrollment,
) -> Result<EnrollmentResponse, ServerError> {
    if enrollment.approved && enrollment.certificate.is_none() {
        let (_, profile): (_, Profile) = server
            .document("profiles", &enrollment.profile_id.to_string())
            .await?;
        if !profile.enabled {
            return Err(ServerError::Forbidden);
        }
        let issued = server
            .authority
            .issue_client(
                enrollment.csr.as_deref().ok_or(ServerError::Invalid)?,
                MachineIdentity {
                    orchestrator_id: enrollment
                        .machine_id
                        .parse()
                        .map_err(|_| ServerError::Invalid)?,
                    profile_id: enrollment.profile_id,
                },
                now(),
                std::time::Duration::from_hours(24),
            )
            .map_err(|_| ServerError::Invalid)?;
        enrollment.certificate = Some(issued.certificate_pem.clone());
        let machine = Machine {
            runtime_backend: None,
            runtime_report: None,
            workspace_git_origins: Vec::new(),
            is_workspace_git_credentials_available: false,
            is_workspace_git_ssh_known_hosts_available: false,
            supports_staged_git_workspaces: false,
            shared_storage_roots: std::collections::BTreeMap::new(),
            id: enrollment.machine_id.clone(),
            profile_id: enrollment.profile_id,
            deployment_id: enrollment.deployment_id.clone(),
            fingerprint: issued.identity.fingerprint_sha256,
            expires_at: issued.identity.expires_at_unix_seconds,
            is_revoked: false,
            is_draining: false,
            last_heartbeat: 0,
            runtime_epoch: None,
            connection_id: None,
            capacity: 0,
            capabilities: std::collections::BTreeSet::new(),
            acp_agents: Vec::new(),
            next_assignment: 0,
            acknowledged_assignment: 0,
            received_events: 0,
        };
        server
            .store
            .apply(vec![
                change("machines", &machine.id, None, &machine)?,
                change("enrollments", id, Some(revision), &enrollment)?,
            ])
            .await?;
    } else {
        server
            .save("enrollments", id, Some(revision), &enrollment)
            .await?;
    }
    Ok(EnrollmentResponse {
        enrollment_id: id.into(),
        state: if enrollment.certificate.is_some() {
            "approved"
        } else {
            "pending"
        }
        .into(),
        certificate_pem: enrollment.certificate.unwrap_or_default().into_bytes(),
        ca_certificate_pem: server.authority.ca_certificate_pem().as_bytes().to_vec(),
    })
}
