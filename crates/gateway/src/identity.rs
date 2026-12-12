use super::transport::status;
use mochiba_guards::MachineAccess as _;
use mochiba_state::now;
use mochiba_state::{Gatehouse, Machine, ServerError};
use orch_control::{EnrollmentResponse, RedeemRequest, RedeemResponse, RenewalRequest};
use tonic::codegen::BoxFuture;
use tonic::{Request, Response, Status};

pub(super) struct Renew(pub Gatehouse);
impl tonic::server::UnaryService<RenewalRequest> for Renew {
    type Response = EnrollmentResponse;
    type Future = BoxFuture<Response<Self::Response>, Status>;
    fn call(&mut self, request: Request<RenewalRequest>) -> Self::Future {
        let server = self.0.clone();
        Box::pin(async move {
            let identity = peer(&server, &request)?;
            let csr = std::str::from_utf8(&request.get_ref().certificate_request_pem)
                .map_err(|_| Status::invalid_argument("invalid CSR"))?;
            if csr.len() > 16384 {
                return Err(Status::invalid_argument("invalid CSR"));
            }
            let _guard = server.mutation.lock().await;
            let id = identity.binding.orchestrator_id.to_string();
            let previous = server
                .store
                .get("renewals", &id)
                .await
                .map_err(ServerError::from)
                .map_err(status)?;
            if let Some(receipt) = &previous {
                let receipt: RenewalReceipt = serde_json::from_value(receipt.value.clone())
                    .map_err(|_| Status::unavailable("invalid renewal state"))?;
                let (_, machine): (_, Machine) =
                    server.document("machines", &id).await.map_err(status)?;
                let (_, profile): (_, mochiba_state::Profile) = server
                    .document("profiles", &machine.profile_id.to_string())
                    .await
                    .map_err(status)?;
                server
                    .ensure_worker_access(machine.deployment_id.as_deref(), None)
                    .await
                    .map_err(status)?;
                if receipt.previous_fingerprint == identity.fingerprint_sha256
                    && receipt.csr_digest == mochiba_state::digest(csr.as_bytes())
                    && receipt.fingerprint == machine.fingerprint
                    && receipt.expires_at > now()
                    && !machine.is_revoked
                    && profile.enabled
                {
                    return Ok(Response::new(EnrollmentResponse {
                        enrollment_id: id,
                        state: "approved".into(),
                        certificate_pem: receipt.certificate_pem.into_bytes(),
                        ca_certificate_pem: server
                            .authority
                            .ca_certificate_pem()
                            .as_bytes()
                            .to_vec(),
                    }));
                }
            }
            let (doc, mut machine) = current(&server, &identity).await.map_err(status)?;
            let issued = server
                .authority
                .issue_client(
                    csr,
                    identity.binding,
                    now(),
                    std::time::Duration::from_hours(24),
                )
                .map_err(|_| Status::invalid_argument("invalid CSR"))?;
            machine.fingerprint = issued.identity.fingerprint_sha256;
            machine.expires_at = issued.identity.expires_at_unix_seconds;
            let receipt = RenewalReceipt {
                previous_fingerprint: identity.fingerprint_sha256,
                csr_digest: mochiba_state::digest(csr.as_bytes()),
                fingerprint: machine.fingerprint.clone(),
                certificate_pem: issued.certificate_pem.clone(),
                expires_at: now() + 600,
            };
            server
                .store
                .apply(vec![
                    mochiba_state::change("machines", &id, Some(doc.revision), &machine)
                        .map_err(status)?,
                    mochiba_state::change(
                        "renewals",
                        &id,
                        previous.map(|record| record.revision),
                        &receipt,
                    )
                    .map_err(status)?,
                ])
                .await
                .map_err(ServerError::from)
                .map_err(status)?;
            Ok(Response::new(EnrollmentResponse {
                enrollment_id: id,
                state: "approved".into(),
                certificate_pem: issued.certificate_pem.into_bytes(),
                ca_certificate_pem: server.authority.ca_certificate_pem().as_bytes().to_vec(),
            }))
        })
    }
}
pub(super) struct Redeem(pub Gatehouse);
impl tonic::server::UnaryService<RedeemRequest> for Redeem {
    type Response = RedeemResponse;
    type Future = BoxFuture<Response<Self::Response>, Status>;
    fn call(&mut self, request: Request<RedeemRequest>) -> Self::Future {
        let server = self.0.clone();
        Box::pin(async move {
            let identity = peer(&server, &request)?;
            let (_, machine) = current(&server, &identity).await.map_err(status)?;
            let request = request.into_inner();
            if request.lease_json.len() > 16384 {
                return Err(Status::invalid_argument("invalid lease"));
            }
            let lease = serde_json::from_slice(&request.lease_json)
                .map_err(|_| Status::invalid_argument("invalid lease"))?;
            let secret = server
                .vault()
                .map_err(status)?
                .redeem_for_machine(
                    &identity.binding.orchestrator_id.to_string(),
                    machine.deployment_id.is_some()
                        || machine.runtime_backend
                            == Some(gatehouse_wire::RuntimeBackend::Firemage),
                    &lease,
                )
                .await
                .map_err(|error| status(error.into()))?;
            Ok(Response::new(RedeemResponse {
                secret_utf8: secret.expose_secret().as_bytes().to_vec(),
            }))
        })
    }
}
pub(super) fn peer<T>(
    server: &Gatehouse,
    request: &Request<T>,
) -> Result<gatehouse_identity::VerifiedIdentity, Status> {
    let certs = request
        .peer_certs()
        .ok_or_else(|| Status::unauthenticated("client certificate required"))?;
    server
        .authority
        .verify_peer(
            certs
                .first()
                .ok_or_else(|| Status::unauthenticated("client certificate required"))?
                .as_ref(),
            now(),
        )
        .map_err(|_| Status::unauthenticated("invalid machine identity"))
}
pub(super) async fn current(
    server: &Gatehouse,
    identity: &gatehouse_identity::VerifiedIdentity,
) -> Result<(gatehouse_store::Document, Machine), ServerError> {
    let (doc, machine): (_, Machine) = server
        .document("machines", &identity.binding.orchestrator_id.to_string())
        .await?;
    let (_, profile): (_, mochiba_state::Profile) = server
        .document("profiles", &machine.profile_id.to_string())
        .await?;
    server
        .ensure_worker_access(machine.deployment_id.as_deref(), None)
        .await?;
    if machine.is_revoked
        || machine.expires_at <= now()
        || machine.fingerprint != identity.fingerprint_sha256
        || machine.profile_id != identity.binding.profile_id
        || !profile.enabled
    {
        return Err(ServerError::Forbidden);
    }
    Ok((doc, machine))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct RenewalReceipt {
    previous_fingerprint: String,
    csr_digest: String,
    fingerprint: String,
    certificate_pem: String,
    expires_at: u64,
}
