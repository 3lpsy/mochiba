use crate::ServerError;
use gatehouse_store::{Change, Document, Store};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
};
use tokio::sync::{Mutex, Notify};

#[derive(Clone)]
pub struct Gatehouse {
    pub agent_tool_rate_limits: Arc<Mutex<BTreeMap<gatehouse_wire::SessionId, VecDeque<u64>>>>,
    pub notification_test_rate_limits: Arc<Mutex<BTreeMap<gatehouse_wire::ActorId, VecDeque<u64>>>>,
    pub webhook_auth_fail_limits: Arc<Mutex<BTreeMap<String, VecDeque<u64>>>>,
    pub webhook_workflow_auth_fail_limits:
        Arc<Mutex<BTreeMap<gatehouse_wire::RequestId, VecDeque<u64>>>>,
    pub webhook_trigger_limits: Arc<Mutex<BTreeMap<gatehouse_wire::RequestId, VecDeque<u64>>>>,
    pub forges: Arc<mochiba_forge::Registry>,
    pub git_outbound_policy: mochiba_forge::OutboundHttpPolicy,
    pub notification_http_policy: notifications::NotificationHttpPolicy,
    pub checkpoint_slots: Arc<tokio::sync::Semaphore>,
    pub git_push_slots: Arc<tokio::sync::Semaphore>,
    pub raster_decode_slots: Arc<tokio::sync::Semaphore>,
    pub voice: crate::voice::VoiceService,
    pub workers: Arc<crate::workers::Registry>,
    pub http: mochiba_http_lifecycle::HttpLifecycle,
    pub notifications: Option<Arc<notifications::Notifications>>,
    pub web_push: Option<Arc<notifications::WebPushService>>,
    pub web_push_slots: Arc<tokio::sync::Semaphore>,
    pub web_push_subscribe_rate_limits:
        Arc<Mutex<BTreeMap<gatehouse_wire::ActorId, VecDeque<u64>>>>,
    pub web_push_test_rate_limits: Arc<Mutex<BTreeMap<gatehouse_wire::ActorId, VecDeque<u64>>>>,
    pub rum: Option<crate::rum::RumConfig>,
    pub workspace_artifacts: Option<Arc<crate::workspace_artifacts::Artifacts>>,
    pub remote_assets: crate::remote_assets::RemoteAssetFetchPolicy,
    pub attachments: Option<Arc<crate::attachments::AttachmentStore>>,
    pub is_workflow_enabled: bool,
    /// Whether this process exports traces; the routers and the gateway take it as state.
    pub is_tracing_enabled: bool,
    pub instance_id: gatehouse_wire::RequestId,
    pub editors: Arc<Mutex<crate::editor::EditorHub>>,
    pub(crate) editor_origin: Option<String>,
    pub previews: Arc<Mutex<crate::preview::PreviewHub>>,
    pub(crate) preview_origin: Option<String>,
    pub terminals: Arc<Mutex<crate::terminal::TerminalHub>>,
    pub streams: Arc<crate::streams::StreamHub>,
    pub egress_traffic: Arc<crate::egress::EgressTrafficRing>,
    pub egress_sessions: Arc<crate::egress::GatehouseEgressRegistry>,
    pub egress_control: Arc<crate::egress::EgressControlHub>,
    pub egress_prompts: Arc<crate::egress::GatehousePromptBroker>,
    pub store: Store,
    pub is_local_login_enabled: bool,
    pub(crate) browser_origin: Option<String>,
    pub(crate) oidc: Option<Arc<crate::oidc::OidcState>>,
    pub vault: Option<Arc<gatehouse_vault::Vault>>,
    pub authority: Arc<gatehouse_identity::IdentityAuthority>,
    pub mutation: Arc<Mutex<()>>,
    pub connections: Arc<Mutex<BTreeMap<String, gatehouse_wire::RequestId>>>,
    pub changed: Arc<Notify>,
}
impl Gatehouse {
    pub fn http_lifecycle(&self) -> mochiba_http_lifecycle::HttpLifecycle {
        self.http.clone()
    }

    pub fn new(store: Store, authority: Arc<gatehouse_identity::IdentityAuthority>) -> Self {
        Self {
            agent_tool_rate_limits: Arc::default(),
            notification_test_rate_limits: Arc::default(),
            webhook_auth_fail_limits: Arc::default(),
            webhook_workflow_auth_fail_limits: Arc::default(),
            webhook_trigger_limits: Arc::default(),
            workers: Arc::default(),
            forges: Arc::default(),
            git_outbound_policy: mochiba_forge::OutboundHttpPolicy::default(),
            notification_http_policy: notifications::NotificationHttpPolicy::default(),
            checkpoint_slots: Arc::new(tokio::sync::Semaphore::new(4)),
            git_push_slots: Arc::new(tokio::sync::Semaphore::new(2)),
            raster_decode_slots: Arc::new(tokio::sync::Semaphore::new(4)),
            http: mochiba_http_lifecycle::HttpLifecycle::default(),
            voice: crate::voice::VoiceService::default(),
            rum: None,
            notifications: None,
            web_push: None,
            web_push_slots: Arc::new(tokio::sync::Semaphore::new(16)),
            web_push_subscribe_rate_limits: Arc::default(),
            web_push_test_rate_limits: Arc::default(),
            workspace_artifacts: None,
            remote_assets: crate::remote_assets::RemoteAssetFetchPolicy::default(),
            attachments: None,
            is_tracing_enabled: false,
            is_workflow_enabled: std::env::var_os("MOCHIBA_WORKFLOWS")
                .is_none_or(|v| v == "true" || v == "1"),
            instance_id: gatehouse_wire::RequestId::new(),
            terminals: Arc::default(),
            streams: Arc::default(),
            egress_traffic: Arc::default(),
            egress_sessions: Arc::default(),
            egress_control: Arc::default(),
            egress_prompts: Arc::default(),
            editors: Arc::default(),
            editor_origin: None,
            previews: Arc::new(Mutex::new(crate::preview::PreviewHub::new())),
            preview_origin: None,
            store,
            authority,
            vault: None,
            oidc: None,
            browser_origin: None,
            is_local_login_enabled: true,
            mutation: Arc::default(),
            connections: Arc::default(),
            changed: Arc::default(),
        }
    }
    #[must_use]
    pub fn with_vault(mut self, vault: Arc<gatehouse_vault::Vault>) -> Self {
        self.vault = Some(vault);
        let _ = self.spawn_vault_revocation_listener();
        self
    }
    #[must_use]
    pub fn with_web_push(mut self, web_push: Arc<notifications::WebPushService>) -> Self {
        self.web_push = Some(web_push);
        self
    }
    #[must_use]
    pub fn with_git_outbound_policy(mut self, policy: mochiba_forge::OutboundHttpPolicy) -> Self {
        self.git_outbound_policy = policy;
        self
    }
    #[must_use]
    pub fn with_notification_http_policy(
        mut self,
        policy: notifications::NotificationHttpPolicy,
    ) -> Self {
        self.notification_http_policy = policy;
        self
    }
    pub async fn prune_rate_limits(&self, now_secs: u64) {
        let cutoff = now_secs.saturating_sub(60);
        prune_deque_map(&self.notification_test_rate_limits, cutoff).await;
        prune_deque_map(&self.webhook_auth_fail_limits, cutoff).await;
        prune_deque_map(&self.webhook_workflow_auth_fail_limits, cutoff).await;
        prune_deque_map(&self.webhook_trigger_limits, cutoff).await;
    }
    pub fn vault(&self) -> Result<&gatehouse_vault::Vault, ServerError> {
        self.vault.as_deref().ok_or(ServerError::Unavailable)
    }
    #[must_use]
    pub fn with_attachments(
        mut self,
        attachments: Arc<crate::attachments::AttachmentStore>,
    ) -> Self {
        self.attachments = Some(attachments);
        self
    }
    pub fn attachments(&self) -> Result<&crate::attachments::AttachmentStore, ServerError> {
        self.attachments.as_deref().ok_or(ServerError::Unavailable)
    }
    pub async fn document<T: DeserializeOwned>(
        &self,
        kind: &str,
        id: &str,
    ) -> Result<(Document, T), ServerError> {
        let document = self
            .store
            .get(kind, id)
            .await?
            .ok_or(ServerError::NotFound)?;
        let value =
            serde_json::from_value(document.value.clone()).map_err(|_| ServerError::Unavailable)?;
        Ok((document, value))
    }
    pub async fn save<T: Serialize>(
        &self,
        kind: &str,
        id: &str,
        revision: Option<u64>,
        value: &T,
    ) -> Result<(), ServerError> {
        self.store
            .apply(vec![change(kind, id, revision, value)?])
            .await?;
        self.changed.notify_waiters();
        Ok(())
    }
}
pub fn change<T: Serialize>(
    kind: &str,
    id: &str,
    revision: Option<u64>,
    value: &T,
) -> Result<Change, ServerError> {
    Ok(Change {
        kind: kind.into(),
        id: id.into(),
        expected_revision: revision,
        value: Some(serde_json::to_value(value).map_err(|_| ServerError::Invalid)?),
    })
}
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn now_ms() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(u64::MAX)
}
pub fn digest(value: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(value))
}
/// The store's record-name rule, so a name valid here is always storable.
pub fn ensure_name(value: &str) -> Result<(), ServerError> {
    if !gatehouse_store::is_record_name(value) {
        return Err(ServerError::Invalid);
    }
    Ok(())
}

async fn prune_deque_map<K: Ord>(map: &Mutex<BTreeMap<K, VecDeque<u64>>>, cutoff: u64) {
    let mut guard = map.lock().await;
    guard.retain(|_, entries| {
        while entries.front().is_some_and(|&ts| ts <= cutoff) {
            entries.pop_front();
        }
        !entries.is_empty()
    });
}
