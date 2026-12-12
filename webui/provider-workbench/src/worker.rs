use gatehouse_webui_api::{ApiError, Client, WorkerLeaseState};
use gatehouse_wire::SessionId;

/// Identifies whether a session launches on a registered orchestrator or an on-demand worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerTarget {
    Registered(String),
    OnDemand(String),
}

impl WorkerTarget {
    pub async fn ready(&self, client: &Client, session: SessionId) -> Result<String, ApiError> {
        let template = match self {
            Self::Registered(machine) => return Ok(machine.clone()),
            Self::OnDemand(template) => template,
        };
        let mut lease = client
            .request_session_worker(session, template.clone())
            .await?;
        loop {
            match lease.state {
                WorkerLeaseState::Ready => return Ok(lease.machine_id),
                WorkerLeaseState::Provisioning | WorkerLeaseState::Enrolling => {
                    gloo_timers::future::TimeoutFuture::new(2500).await;
                    lease = client.worker(session.as_uuid()).await?;
                }
                WorkerLeaseState::Releasing | WorkerLeaseState::Released => {
                    return Err(ApiError::RuntimeUnavailable);
                }
            }
        }
    }
}
