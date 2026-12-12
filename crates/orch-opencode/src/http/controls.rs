use super::OpenCodeHttp;
use crate::error;
use gatehouse_wire::ApprovalPolicy;
use orch_driver::DriverError;
use orch_opencode_wire::ProviderSession;
use reqwest::{Method, StatusCode};

impl OpenCodeHttp {
    pub(crate) async fn is_plan_available(&self, directory: &str) -> Result<bool, DriverError> {
        let mut url = self.url(&["agent"])?;
        url.query_pairs_mut().append_pair("directory", directory);
        let response = self
            .bounded(
                self.request(Method::GET, url),
                &[StatusCode::OK],
                1024 * 1024,
                "agent discovery",
            )
            .await?;
        let agents: Vec<orch_opencode_wire::Agent> = serde_json::from_slice(&response)
            .map_err(|_| error::protocol("invalid OpenCode agent catalog"))?;
        Ok(agents
            .iter()
            .any(orch_opencode_wire::Agent::is_primary_plan))
    }

    pub(crate) async fn set_permissions(
        &self,
        directory: &str,
        session: &str,
        policy: ApprovalPolicy,
    ) -> Result<(), DriverError> {
        if !self
            .is_permission_update_supported
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(error::protocol(
                "This OpenCode version does not support session permission updates",
            ));
        }
        ProviderSession::ensure_id(session).map_err(error::wire)?;
        let action = match policy {
            ApprovalPolicy::Never => "deny",
            ApprovalPolicy::FullAccess => "allow",
            ApprovalPolicy::OnRequest | ApprovalPolicy::OnFailure | ApprovalPolicy::Untrusted => {
                "ask"
            }
            ApprovalPolicy::Auto => {
                return Err(error::protocol(
                    "This OpenCode connection does not expose Auto mode",
                ));
            }
        };
        let mut url = self.url(&["session", session])?;
        url.query_pairs_mut().append_pair("directory", directory);
        let request = self.request(Method::PATCH, url).json(
            &serde_json::json!({"permission":[{"permission":"*","pattern":"*","action":action}]}),
        );
        let body = self
            .bounded(
                request,
                &[StatusCode::OK],
                orch_opencode_wire::MAX_HTTP_BODY_BYTES,
                "session permission update",
            )
            .await?;
        let updated = ProviderSession::decode(&body).map_err(error::wire)?;
        if updated.id != session {
            return Err(error::protocol(
                "Permission response belongs to a different session",
            ));
        }
        let response: serde_json::Value = serde_json::from_slice(&body)
            .map_err(|_| error::protocol("Invalid session permission response"))?;
        if response["permission"]
            != serde_json::json!([{"permission":"*","pattern":"*","action":action}])
        {
            return Err(error::protocol(
                "The agent did not confirm the requested permission rules",
            ));
        }
        Ok(())
    }
}
