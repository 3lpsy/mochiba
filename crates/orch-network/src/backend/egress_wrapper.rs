use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use gatehouse_wire::{CredentialDeliveryMode, RuntimeCapability};
use mochiba_egress_engine::write_git_ssh_files;
use orch_runtime::{
    BackendKind, ExecutionBackend, HostIdentity, LaunchSpec, PersistedRuntimeIdentity,
    ProcessInspection, PtySession, PtySpec, RunningProcess, RuntimeError, RuntimeIdentity,
    RuntimeProcessId, RuntimeReconcileOutcome,
};

use super::egress_lease::{EgressBackendOptions, EgressProxyLease, is_ssh_socket_reachable};
use super::policy_spec::{
    apply_isolation_handoff, derive_session_key, ensure_egress_bind_compatible,
    ensure_home_binding, resolve_runtime_trust_path,
};
use super::process::ProxyProcess;
use super::trust::TrustFile;

/// Dual-placement execution backend wrapper for Tier 1 `EgressEngine` and Tier 2 `EgressTunnelForwarder`.
pub struct EgressProxyBackend {
    inner: Arc<dyn ExecutionBackend>,
    lease: Arc<Mutex<Option<EgressProxyLease>>>,
    http_addr: SocketAddr,
    extra_proxy_tcp: Vec<SocketAddr>,
    default_session_key: String,
    options: EgressBackendOptions,
    process: Mutex<Option<RuntimeProcessId>>,
    proxy_capabilities: BTreeSet<RuntimeCapability>,
    host_home: PathBuf,
    trust: Option<TrustFile>,
}

impl EgressProxyBackend {
    pub fn new(
        inner: Arc<dyn ExecutionBackend>,
        lease: EgressProxyLease,
        host_home: &Path,
        trust_pem: Option<(&Path, String)>,
        options: EgressBackendOptions,
    ) -> Result<Self, RuntimeError> {
        let http_addr = lease.http_addr();
        ensure_egress_bind_compatible(inner.kind(), http_addr.ip(), lease.is_tier2())?;
        let host_home = std::fs::canonicalize(host_home)
            .map_err(|err| RuntimeError::io("resolve egress home", err))?;

        let mut proxy_capabilities = BTreeSet::from([
            RuntimeCapability::HttpPolicy,
            RuntimeCapability::DnsPolicy,
            RuntimeCapability::EgressTelemetry,
        ]);
        if lease.is_tier2() {
            proxy_capabilities.insert(RuntimeCapability::GatehouseEgressTunnel);
        }
        if options.is_egress_injection_active {
            proxy_capabilities.insert(RuntimeCapability::EgressCredentialInjection);
        }
        if lease.socks5_addr().is_some() {
            proxy_capabilities.insert(RuntimeCapability::Socks5Proxy);
        }
        if options.is_service_tunnels_enabled {
            proxy_capabilities.insert(RuntimeCapability::ServiceTunnels);
        }
        if lease.ssh_agent_socket().is_some() {
            if !is_ssh_socket_reachable(inner.kind()) {
                return Err(RuntimeError::Unsupported(
                    "Git SSH agent socket is only supported on Local, Docker, Podman, and Bwrap backends",
                ));
            }
            proxy_capabilities.insert(RuntimeCapability::GitSshProxy);
        }

        let trust = match trust_pem {
            Some((path, pem)) => {
                proxy_capabilities.insert(RuntimeCapability::TlsInterception);
                Some(TrustFile::from_pem(path, pem)?)
            }
            None => None,
        };

        let mut extra_proxy_tcp = Vec::new();
        if let Some(socks) = lease.socks5_addr() {
            extra_proxy_tcp.push(socks);
        }
        for (_, _, tunnel_addr) in lease.ssh_tunnel_addrs() {
            extra_proxy_tcp.push(*tunnel_addr);
        }

        let default_session_key =
            derive_session_key(options.isolation.session_key.as_deref(), "egress");
        let backend = Self {
            inner,
            lease: Arc::new(Mutex::new(Some(lease))),
            http_addr,
            extra_proxy_tcp,
            default_session_key,
            options,
            process: Mutex::new(None),
            proxy_capabilities,
            host_home,
            trust,
        };
        backend.ensure_trust_file()?;
        Ok(backend)
    }

    fn ensure_trust_file(&self) -> Result<(), RuntimeError> {
        if let Some(trust) = &self.trust {
            trust.ensure_valid_under(&self.host_home)?;
        }
        Ok(())
    }

    fn prepare_inner_spec(&self, spec: &LaunchSpec) -> Result<LaunchSpec, RuntimeError> {
        if !spec.required_capabilities.is_subset(&self.capabilities()) {
            return Err(RuntimeError::Unsupported("required runtime capabilities"));
        }
        ensure_home_binding(self.inner.kind(), &self.host_home, spec)?;
        self.ensure_trust_file()?;
        let mut inner_spec = spec.clone();
        for cap in &self.proxy_capabilities {
            inner_spec.required_capabilities.remove(cap);
        }
        let mut isolation_opts = self.options.isolation.clone();
        for addr in &self.extra_proxy_tcp {
            if !isolation_opts.extra_allowed_tcp.contains(addr) {
                isolation_opts.extra_allowed_tcp.push(*addr);
            }
        }
        let session_key = derive_session_key(
            isolation_opts.session_key.as_deref(),
            &self.default_session_key,
        );
        apply_isolation_handoff(
            &mut inner_spec,
            &self.inner.capabilities(),
            self.http_addr,
            &session_key,
            &isolation_opts,
        )?;
        Ok(inner_spec)
    }

    fn inject_egress_env(
        &self,
        spec: &LaunchSpec,
        inner_spec: &mut LaunchSpec,
    ) -> Result<(), RuntimeError> {
        // Insert opaque EgressInjected placeholders FIRST so they can never override proxy/CA/SSH env.
        for binding in &self.options.bindings {
            if matches!(
                binding.delivery,
                CredentialDeliveryMode::EgressInjected { .. }
            ) {
                if let (Some(env_name), Some(placeholder)) =
                    (&binding.environment_name, &binding.placeholder)
                {
                    inner_spec.environment.insert_plain(env_name, placeholder)?;
                }
                for (extra_name, extra_val) in &binding.extra_env {
                    inner_spec.environment.insert_plain(extra_name, extra_val)?;
                }
            }
        }

        let lease_guard = lock(&self.lease, "egress lease lock poisoned")?;
        let lease = lease_guard
            .as_ref()
            .ok_or(RuntimeError::Unsupported("expired egress lease"))?;
        let http_url = lease.http_proxy_url();
        for name in ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"] {
            inner_spec
                .environment
                .insert_secret(name, http_url.clone())?;
        }
        for name in ["NO_PROXY", "no_proxy"] {
            inner_spec.environment.insert_plain(name, "")?;
        }
        inner_spec
            .environment
            .insert_plain("GIT_HTTP_PROXY_AUTHMETHOD", "basic")?;

        if let Some(socks_url) = lease.socks5_proxy_url() {
            for name in ["ALL_PROXY", "SOCKS_PROXY", "all_proxy", "socks_proxy"] {
                inner_spec
                    .environment
                    .insert_secret(name, socks_url.clone())?;
            }
        }

        if let Some(trust) = &self.trust {
            let runtime_trust =
                resolve_runtime_trust_path(self.inner.kind(), spec, trust, inner_spec);
            let trust_str = runtime_trust
                .to_str()
                .ok_or(RuntimeError::invalid("proxy_trust", "requires UTF-8 path"))?;
            for name in [
                "SSL_CERT_FILE",
                "NODE_EXTRA_CA_CERTS",
                "REQUESTS_CA_BUNDLE",
                "GIT_SSL_CAINFO",
                "CURL_CA_BUNDLE",
                "CARGO_HTTP_CAINFO",
            ] {
                inner_spec.environment.insert_plain(name, trust_str)?;
            }
        }

        if self.options.is_aws_sigv4_active {
            inner_spec
                .environment
                .insert_plain("AWS_REQUEST_CHECKSUM_CALCULATION", "when_required")?;
        }

        if let Some(host_agent_sock) = lease.ssh_agent_socket()
            && !self.options.git_ssh_bindings.is_empty()
        {
            let host_ssh_dir = self.host_home.join("ssh");
            let runtime_ssh_dir = spec.home_directory.join("ssh");
            let sock_name = host_agent_sock
                .file_name()
                .ok_or_else(|| RuntimeError::invalid("ssh_agent", "missing socket filename"))?;
            let runtime_agent_sock = runtime_ssh_dir.join(sock_name);
            let generated = write_git_ssh_files(
                &host_ssh_dir,
                &runtime_ssh_dir,
                &runtime_agent_sock,
                &self.options.git_ssh_bindings,
            )
            .map_err(|err| {
                RuntimeError::Backend(format!("git SSH config generation failed: {err}"))
            })?;
            for (k, v) in generated.env_vars {
                inner_spec.environment.insert_plain(k, v)?;
            }
        }
        Ok(())
    }

    fn ensure_owned_process(&self, id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        let expected = lock(&self.process, "egress process lock poisoned")?.clone();
        if expected.as_ref() != Some(id) {
            return Err(RuntimeError::Unsupported("process outside egress session"));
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
impl ExecutionBackend for EgressProxyBackend {
    fn kind(&self) -> BackendKind {
        self.inner.kind()
    }

    fn capabilities(&self) -> BTreeSet<RuntimeCapability> {
        let mut caps = self.inner.capabilities();
        if matches!(
            self.inner.kind(),
            BackendKind::Local | BackendKind::Firemage
        ) {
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
            let mut process = lock(&self.process, "egress process lock poisoned")?;
            if process.is_some() {
                return Err(RuntimeError::Unsupported(
                    "multiple processes sharing an egress lease",
                ));
            }
            *process = Some(RuntimeProcessId::parse("egress-starting")?);
        }
        self.inject_egress_env(&spec, &mut inner_spec)?;
        let process = match self.inner.spawn(inner_spec).await {
            Ok(process) => process,
            Err(error) => {
                lock(&self.lease, "egress lease lock poisoned")?.take();
                return Err(error);
            }
        };
        *lock(&self.process, "egress process lock poisoned")? = Some(process.id().clone());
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
        lock(&self.lease, "egress lease lock poisoned")?.take();
        Ok(())
    }

    async fn spawn_pty(&self, spec: PtySpec) -> Result<Arc<dyn PtySession>, RuntimeError> {
        if matches!(
            self.inner.kind(),
            BackendKind::Local | BackendKind::Firemage
        ) {
            return Err(RuntimeError::Unsupported(
                "local PTY cannot enforce egress proxy policy",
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
