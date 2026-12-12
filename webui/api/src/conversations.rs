use crate::{ApiError, Client};
pub use gatehouse_conversation::*;
use gatehouse_wire::SessionId;
impl Client {
    pub async fn recover_switch(&self, session: SessionId) -> Result<Conversation, ApiError> {
        self.post(
            &format!("/api/v1/sessions/{session}/switch/recover"),
            &serde_json::json!({}),
        )
        .await
    }
    pub async fn conversation(&self, session: SessionId) -> Result<Conversation, ApiError> {
        self.get(&format!("/api/v1/sessions/{session}/conversation"))
            .await
    }
    pub async fn preview_switch(
        &self,
        session: SessionId,
        request: &SwitchRequest,
    ) -> Result<SwitchPreview, ApiError> {
        self.post(
            &format!("/api/v1/sessions/{session}/switch/preview"),
            request,
        )
        .await
    }
    pub async fn switch_agent(
        &self,
        session: SessionId,
        request: &ConfirmSwitch,
    ) -> Result<Conversation, ApiError> {
        self.post(&format!("/api/v1/sessions/{session}/switch"), request)
            .await
    }
}

impl Client {
    pub async fn checkpoints(
        &self,
        session: SessionId,
        after: u64,
    ) -> Result<CheckpointPage, ApiError> {
        self.get(&format!(
            "/api/v1/sessions/{session}/checkpoints?after={after}"
        ))
        .await
    }
    pub async fn restore_checkpoint(
        &self,
        checkpoint: TurnCheckpoint,
        request: &RestoreCheckpoint,
    ) -> Result<TurnCheckpoint, ApiError> {
        self.post(
            &format!(
                "/api/v1/sessions/{}/checkpoints/{}/restore",
                checkpoint.session_id, checkpoint.sequence
            ),
            request,
        )
        .await
    }
    pub async fn fork_checkpoint(
        &self,
        checkpoint: TurnCheckpoint,
        request: &ForkCheckpoint,
    ) -> Result<TurnCheckpoint, ApiError> {
        self.post(
            &format!(
                "/api/v1/sessions/{}/checkpoints/{}/fork",
                checkpoint.session_id, checkpoint.sequence
            ),
            request,
        )
        .await
    }
    pub async fn restored_history(
        &self,
        session: SessionId,
        after: u64,
    ) -> Result<Option<RestoredHistory>, ApiError> {
        self.get(&format!(
            "/api/v1/sessions/{session}/restored-history?after={after}"
        ))
        .await
    }
}

impl Client {
    pub async fn delegate_task(
        &self,
        id: SessionId,
        request: &DelegateTask,
    ) -> Result<DelegatedRun, ApiError> {
        self.post(&format!("/api/v1/sessions/{id}/delegations"), request)
            .await
    }
    pub async fn delegated_runs(
        &self,
        id: SessionId,
        after: Option<gatehouse_wire::RequestId>,
    ) -> Result<DelegationPage, ApiError> {
        let query = after.map_or_else(String::new, |cursor| format!("?after={cursor}"));
        self.get(&format!("/api/v1/sessions/{id}/delegations{query}"))
            .await
    }
}

impl Client {
    pub async fn child_output(
        &self,
        source: SessionId,
        run: gatehouse_wire::RequestId,
        child: SessionId,
        after: u64,
    ) -> Result<ChildOutputPage, ApiError> {
        self.get(&format!(
            "/api/v1/sessions/{source}/delegations/{run}/children/{child}/output?after={after}"
        ))
        .await
    }
}

impl Client {
    pub async fn revert_thread(
        &self,
        checkpoint: TurnCheckpoint,
        request: &RevertThread,
    ) -> Result<Conversation, ApiError> {
        self.post(
            &format!(
                "/api/v1/sessions/{}/checkpoints/{}/revert",
                checkpoint.session_id, checkpoint.sequence
            ),
            request,
        )
        .await
    }
}

impl Client {
    pub async fn checkpoint_changes(
        &self,
        id: SessionId,
        sequence: u64,
        path: Option<&str>,
    ) -> Result<gatehouse_wire::GitResult, ApiError> {
        let query = path
            .map(|p| {
                let pairs = url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("path", p)
                    .finish();
                format!("?{pairs}")
            })
            .unwrap_or_default();
        self.get(&format!(
            "/api/v1/sessions/{id}/checkpoints/{sequence}/changes{query}"
        ))
        .await
    }
}
