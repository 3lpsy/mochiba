use super::policy_spec::{
    PolicyIsolationOptions, apply_isolation_handoff, derive_session_key,
    ensure_backend_bind_compatible, ensure_home_binding, resolve_runtime_trust_path,
};
use super::process::ProxyProcess;
use super::trust::TrustFile;
use crate::{CertificateAuthority, PolicyProxyLease};
use async_trait::async_trait;
use gatehouse_wire::{RuntimeCapability, TlsInspection};
use orch_runtime::{
    BackendKind, ExecutionBackend, HostIdentity, LaunchSpec, PersistedRuntimeIdentity,
    ProcessInspection, PtySession, PtySpec, RunningProcess, RuntimeError, RuntimeIdentity,
    RuntimeProcessId, RuntimeReconcileOutcome,
};
use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// Wraps an execution backend with per-session authenticated policy proxy env and isolation handoff.
pub struct PolicyProxyBackend {
    inner: Arc<dyn ExecutionBackend>,
    lease: Arc<Mutex<Option<PolicyProxyLease>>>,
    proxy_address: SocketAddr,
    default_session_key: String,
    isolation_options: PolicyIsolationOptions,
    process: Mutex<Option<RuntimeProcessId>>,
    proxy_capabilities: BTreeSet<RuntimeCapability>,
    host_home: PathBuf,
    trust: Option<TrustFile>,
}

impl PolicyProxyBackend {
    pub fn new(
        inner: Arc<dyn ExecutionBackend>,
        lease: PolicyProxyLease,
        host_home: &Path,
        trust: Option<(&Path, &CertificateAuthority)>,
    ) -> Result<Self, RuntimeError> {
        ensure_backend_bind_compatible(inner.kind(), lease.address().ip())?;
        let host_home = std::fs::canonicalize(host_home)
            .map_err(|error| RuntimeError::io("resolve proxy home", error))?;
        let mut proxy_capabilities =
            BTreeSet::from([RuntimeCapability::HttpPolicy, RuntimeCapability::DnsPolicy]);
        let trust = match (lease.tls(), trust) {
            (TlsInspection::Intercept, Some((host_file, ca))) => {
                proxy_capabilities.insert(RuntimeCapability::TlsInterception);
                Some(TrustFile::new(host_file, ca)?)
            }
            (TlsInspection::Intercept, None) => {
                return Err(RuntimeError::invalid(
                    "proxy_trust",
                    "TLS interception requires a public CA file",
                ));
            }
            (TlsInspection::Passthrough, Some(_)) => {
                return Err(RuntimeError::invalid(
                    "proxy_trust",
                    "passthrough mode does not accept an interception CA",
                ));
            }
            (TlsInspection::Passthrough, None) => None,
        };
        let proxy_address = lease.address();
        let default_session_key = derive_session_key(None, lease.username());
        let backend = Self {
            inner,
            lease: Arc::new(Mutex::new(Some(lease))),
            proxy_address,
            default_session_key,
            isolation_options: PolicyIsolationOptions::default(),
            process: Mutex::new(None),
            proxy_capabilities,
            host_home,
            trust,
        };
        backend.ensure_trust_file()?;
        Ok(backend)
    }

    /// Advertises and strips `ServiceTunnels` when the local orchestrator provides tunnel forwarding.
    #[must_use]
    pub fn with_service_tunnels(mut self) -> Self {
        self.proxy_capabilities
            .insert(RuntimeCapability::ServiceTunnels);
        self
    }

    #[must_use]
    pub fn with_isolation_options(mut self, options: PolicyIsolationOptions) -> Self {
        self.isolation_options = options;
        self
    }

    fn ensure_trust_file(&self) -> Result<(), RuntimeError> {
        if let Some(trust) = &self.trust {
            trust.ensure_valid_under(&self.host_home)?;
        }
        Ok(())
    }

    fn prepare_inner_spec(&self, spec: &LaunchSpec) -> Result<LaunchSpec, RuntimeError> {
        // Validate full required capabilities before stripping proxy-provided ones.
        if !spec.required_capabilities.is_subset(&self.capabilities()) {
            return Err(RuntimeError::Unsupported("required runtime capabilities"));
        }
        ensure_home_binding(self.inner.kind(), &self.host_home, spec)?;
        self.ensure_trust_file()?;
        let mut inner_spec = spec.clone();
        for cap in &self.proxy_capabilities {
            inner_spec.required_capabilities.remove(cap);
        }
        let session_key = derive_session_key(
            self.isolation_options.session_key.as_deref(),
            &self.default_session_key,
        );
        apply_isolation_handoff(
            &mut inner_spec,
            &self.inner.capabilities(),
            self.proxy_address,
            &session_key,
            &self.isolation_options,
        )?;
        Ok(inner_spec)
    }

    fn inject_proxy_env(
        &self,
        spec: &LaunchSpec,
        inner_spec: &mut LaunchSpec,
    ) -> Result<(), RuntimeError> {
        let lease_guard = lock(&self.lease, "proxy lease lock poisoned")?;
        let lease = lease_guard
            .as_ref()
            .ok_or(RuntimeError::Unsupported("expired proxy lease"))?;
        let url = format!(
            "http://{}:{}@{}",
            lease.username(),
            lease.password(),
            lease.address()
        );
        for name in ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"] {
            inner_spec.environment.insert_secret(name, url.clone())?;
        }
        for name in ["NO_PROXY", "no_proxy"] {
            inner_spec.environment.insert_plain(name, "")?;
        }
        if let Some(trust) = &self.trust {
            let runtime_trust =
                resolve_runtime_trust_path(self.inner.kind(), spec, trust, inner_spec);
            let trust_str = runtime_trust
                .to_str()
                .ok_or(RuntimeError::invalid("proxy_trust", "requires UTF-8 path"))?;
            for name in [
                "NODE_EXTRA_CA_CERTS",
                "SSL_CERT_FILE",
                "REQUESTS_CA_BUNDLE",
                "CURL_CA_BUNDLE",
            ] {
                inner_spec.environment.insert_plain(name, trust_str)?;
            }
        }
        Ok(())
    }

    fn ensure_owned_process(&self, id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        let expected = lock(&self.process, "proxy process lock poisoned")?.clone();
        if expected.as_ref() != Some(id) {
            return Err(RuntimeError::Unsupported("process outside proxy session"));
        }
        Ok(())
    }
}

fn lock<'a, T>(
    mutex: &'a Mutex<T>,
    message: &'static str,
) -> Result<MutexGuard<'a, T>, RuntimeError> {
    mutex
        .lock()
        .map_err(|_| RuntimeError::Backend(message.into()))
}

#[async_trait]
impl ExecutionBackend for PolicyProxyBackend {
    fn kind(&self) -> BackendKind {
        self.inner.kind()
    }
    fn capabilities(&self) -> BTreeSet<RuntimeCapability> {
        let mut caps = self.inner.capabilities();
        if matches!(
            self.inner.kind(),
            BackendKind::Local | BackendKind::Firemage
        ) {
            // Host shells cannot enforce the policy proxy; never advertise Pty on policy-wrapped local backends.
            caps.remove(&RuntimeCapability::Pty);
        }
        caps.extend(self.proxy_capabilities.iter().copied());
        caps
    }
    fn ensure_supported(&self, spec: &LaunchSpec) -> Result<(), RuntimeError> {
        let inner_spec = self.prepare_inner_spec(spec)?;
        self.inner.ensure_supported(&inner_spec)
    }
    async fn host_identity(
        &self,
        identity: &RuntimeIdentity,
    ) -> Result<Option<HostIdentity>, RuntimeError> {
        self.inner.host_identity(identity).await
    }
    async fn spawn(&self, spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        let mut inner_spec = self.prepare_inner_spec(&spec)?;
        self.inner.ensure_supported(&inner_spec)?;
        {
            let mut process = lock(&self.process, "proxy process lock poisoned")?;
            if process.is_some() {
                return Err(RuntimeError::Unsupported(
                    "multiple processes sharing a proxy lease",
                ));
            }
            *process = Some(RuntimeProcessId::parse("proxy-starting")?);
        }
        self.inject_proxy_env(&spec, &mut inner_spec)?;
        let process = match self.inner.spawn(inner_spec).await {
            Ok(process) => process,
            Err(error) => {
                lock(&self.lease, "proxy lease lock poisoned")?.take();
                return Err(error);
            }
        };
        *lock(&self.process, "proxy process lock poisoned")? = Some(process.id().clone());
        Ok(Arc::new(ProxyProcess {
            inner: process,
            lease: Arc::clone(&self.lease),
        }))
    }
    async fn inspect(&self, id: &RuntimeProcessId) -> Result<ProcessInspection, RuntimeError> {
        self.ensure_owned_process(id)?;
        self.inner.inspect(id).await
    }
    async fn destroy(&self, id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        self.ensure_owned_process(id)?;
        self.inner.destroy(id).await?;
        lock(&self.lease, "proxy lease lock poisoned")?.take();
        Ok(())
    }
    async fn spawn_pty(&self, spec: PtySpec) -> Result<Arc<dyn PtySession>, RuntimeError> {
        if matches!(
            self.inner.kind(),
            BackendKind::Local | BackendKind::Firemage
        ) {
            return Err(RuntimeError::Unsupported(
                "local PTY cannot enforce network proxy policy",
            ));
        }
        self.ensure_owned_process(&spec.process_id)?;
        self.inner.spawn_pty(spec).await
    }
    async fn reconcile_runtime(
        &self,
        process_id: &RuntimeProcessId,
        identity: &PersistedRuntimeIdentity,
    ) -> Result<RuntimeReconcileOutcome, RuntimeError> {
        self.inner.reconcile_runtime(process_id, identity).await
    }
}
