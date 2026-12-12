use super::transport::serve;
use gatehouse_wire::{
    ActorId, ApprovalPolicy, CommandId, EventEnvelope, ExecutionTarget, HarnessEvent, HarnessKind,
    HarnessOptions, ProfileId, RequestId, RuntimeConstraints, SessionAction, SessionId,
    SessionIdentity, StartSessionEnvelope, StartSessionRequest, TurnId,
};
use mochiba_accounts::ApiTokens as _;
use mochiba_enrollment::{EnrollmentService as _, MintEnrollment};
use mochiba_sessions::SessionPolicy as _;
use mochiba_state::{Gatehouse, Machine, Principal, Profile};
use orch_control::{
    ClientMessage, ControlConnection, ControlConnector, EnrollmentRequest, GrpcConnector,
    Heartbeat, ServerMessage, TlsConfig,
};
use orch_runtime::SecretString;
use std::collections::BTreeSet;
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub struct Fixture {
    pub server: Gatehouse,
    pub vault: Arc<gatehouse_vault::Vault>,
    pub admin: Principal,
    pub profile: Profile,
    pub endpoint: String,
    pub ca: Vec<u8>,
    tasks: Vec<tokio::task::JoinHandle<Result<(), tonic::transport::Error>>>,
    _directory: tempfile::TempDir,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}
impl Fixture {
    pub async fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        let authority = gatehouse_identity::IdentityAuthority::load_or_create(
            directory.path().join("identity"),
            now(),
        )
        .unwrap();
        let server = Gatehouse::new(
            gatehouse_store::Store::connect("sqlite::memory:")
                .await
                .unwrap(),
            Arc::new(authority),
        );
        let vault = Arc::new(
            gatehouse_vault::Vault::open(server.store.clone(), &directory.path().join("vault.key"))
                .await
                .unwrap(),
        );
        let attachments = Arc::new(
            mochiba_state::attachments::AttachmentStore::new(directory.path().join("attachments"))
                .unwrap(),
        );
        let server = server
            .with_vault(vault.clone())
            .with_attachments(attachments);
        let token = "b".repeat(64);
        server.bootstrap(ActorId::new(), &token).await.unwrap();
        let admin = server.authenticate(&token).await.unwrap();
        let profile = Profile {
            id: ProfileId::new(),
            name: "test".into(),
            harnesses: [HarnessKind::Claude].into(),
            workspace_roots: vec!["/workspace".into()],
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            runtime: RuntimeConstraints::default(),
            enabled: true,
            max_sessions: 8,
            allowed_actions: [
                SessionAction::Start,
                SessionAction::Observe,
                SessionAction::SendInput,
                SessionAction::Terminate,
            ]
            .into(),
            approval_policies: [ApprovalPolicy::Untrusted].into(),
            skill_ids: std::collections::BTreeSet::default(),
            tunnel_ids: std::collections::BTreeSet::new(),
            secret_bindings: Vec::new(),
            assets: vec![],
            agent_tools: gatehouse_wire::AgentToolPolicy::default(),
            allowed_mcp_server_ids: std::collections::BTreeSet::new(),
            acp_agent_ids: std::collections::BTreeSet::new(),
        };
        server
            .put_profile(&admin, None, profile.clone())
            .await
            .unwrap();
        let (endpoint, ca, task) = serve(server.clone()).await;
        Self {
            server,
            vault,
            admin,
            profile,
            endpoint,
            ca,
            tasks: vec![task],
            _directory: directory,
        }
    }
    pub async fn second_instance(&mut self) -> (String, Vec<u8>) {
        let other = Gatehouse::new(self.server.store.clone(), self.server.authority.clone())
            .with_vault(self.vault.clone());
        let (endpoint, ca, task) = serve(other).await;
        self.tasks.push(task);
        (endpoint, ca)
    }
    pub async fn enroll(&self, name: &str) -> Runner {
        let token = self
            .server
            .mint_enrollment(
                &self.admin,
                MintEnrollment {
                    machine_name: name.into(),
                    profile_id: self.profile.id,
                    requires_approval: false,
                },
            )
            .await
            .unwrap();
        let csr = gatehouse_identity::generate_csr().unwrap();
        let enrollment = GrpcConnector::enroll(
            &self.endpoint,
            &self.ca,
            EnrollmentRequest {
                machine_name: name.into(),
                certificate_request_pem: csr.certificate_request_pem.into_bytes(),
                bootstrap_token: SecretString::new(token),
            },
        )
        .await
        .unwrap();
        assert!(enrollment.is_approved);
        let id = self
            .server
            .store
            .get("enrollments", &enrollment.enrollment_id)
            .await
            .unwrap()
            .unwrap()
            .value["machine_id"]
            .as_str()
            .unwrap()
            .to_owned();
        Runner {
            id,
            epoch: RequestId::new(),
            tls: TlsConfig {
                endpoint: self.endpoint.clone(),
                server_ca_pem: self.ca.clone(),
                client_certificate_pem: enrollment.certificate_pem,
                client_private_key_pem: SecretString::new(csr.private_key_pem.expose_secret()),
            },
        }
    }
    pub fn start(&self) -> StartSessionEnvelope {
        StartSessionEnvelope {
            actor_id: self.admin.actor_id,
            idempotency_key: CommandId::new(),
            request: StartSessionRequest {
                session_id: SessionId::new(),
                owner_id: self.admin.actor_id,
                profile_id: self.profile.id,
                harness: HarnessKind::Claude,
                workspace: "/workspace/test".into(),
                execution: self.profile.execution.clone(),
                options: HarnessOptions {
                    approval_policy: ApprovalPolicy::Untrusted,
                    ..HarnessOptions::default()
                },
                assets: vec![],
                allowed_actions: self.profile.allowed_actions.clone(),
            },
        }
    }
    pub async fn machine(&self, id: &str) -> Machine {
        serde_json::from_value(
            self.server
                .store
                .get("machines", id)
                .await
                .unwrap()
                .unwrap()
                .value,
        )
        .unwrap()
    }
}
pub struct Runner {
    pub id: String,
    pub epoch: RequestId,
    pub tls: TlsConfig,
}
impl Runner {
    pub fn hello(&self, ack: u64) -> ClientMessage {
        ClientMessage::Hello {
            heartbeat: Heartbeat {
                runtime_backend: None,
                runtime_report: None,
                workspace_git_origins: Vec::new(),
                is_workspace_git_credentials_available: false,
                is_workspace_git_ssh_known_hosts_available: false,
                supports_staged_git_workspaces: false,
                shared_storage_roots: std::collections::BTreeMap::new(),
                orchestrator_id: self.id.clone(),
                version: "test".into(),
                capabilities: BTreeSet::new(),
                acp_agents: Vec::new(),
                capacity: 8,
            },
            acknowledged_assignment: ack,
            runtime_epoch: self.epoch,
        }
    }
    pub fn connector(&self) -> GrpcConnector {
        GrpcConnector::new(TlsConfig {
            endpoint: self.tls.endpoint.clone(),
            server_ca_pem: self.tls.server_ca_pem.clone(),
            client_certificate_pem: self.tls.client_certificate_pem.clone(),
            client_private_key_pem: SecretString::new(
                self.tls.client_private_key_pem.expose_secret(),
            ),
        })
        .unwrap()
    }
    pub async fn connect(&self, ack: u64) -> Box<dyn ControlConnection> {
        self.connector().connect(self.hello(ack)).await.unwrap()
    }
}
pub async fn receive(
    connection: &mut dyn ControlConnection,
) -> Result<Option<ServerMessage>, orch_control::ControlError> {
    tokio::time::timeout(Duration::from_secs(5), connection.receive())
        .await
        .expect("gateway response timeout")
}
pub fn event(id: SessionId, sequence: u64) -> EventEnvelope {
    EventEnvelope {
        session_id: id,
        sequence,
        emitted_at_unix_ms: now() * 1000,
        event: HarnessEvent::TextDelta {
            turn_id: TurnId::new(),
            text: "hello".into(),
        },
    }
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
