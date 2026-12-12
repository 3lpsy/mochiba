use super::process::ProxyProcess;
use crate::{CertificateAuthority, ProxyLease};
use async_trait::async_trait;
use gatehouse_wire::RuntimeCapability;
use orch_runtime::{
    BackendKind, ExecutionBackend, HostIdentity, LaunchSpec, PersistedRuntimeIdentity,
    ProcessInspection, PtySession, PtySpec, RunningProcess, RuntimeError, RuntimeIdentity,
    RuntimeProcessId, RuntimeReconcileOutcome,
};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// Optional local proxy configuration. It adds no network or trust-isolation guarantee.
pub struct ProxyBackend {
    inner: Arc<dyn ExecutionBackend>,
    lease: Arc<Mutex<Option<ProxyLease>>>,
    process: Mutex<Option<RuntimeProcessId>>,
    home: PathBuf,
    trust_file: PathBuf,
    trust_pem: String,
}

impl ProxyBackend {
    pub fn new(
        inner: Arc<dyn ExecutionBackend>,
        lease: ProxyLease,
        home: &Path,
        trust_file: &Path,
        ca: &CertificateAuthority,
    ) -> Result<Self, RuntimeError> {
        if !trust_file.is_absolute() {
            return Err(RuntimeError::invalid(
                "proxy_trust",
                "requires absolute certificate path",
            ));
        }
        if inner.kind() != BackendKind::Local {
            return Err(RuntimeError::Unsupported(
                "host loopback proxy in isolated runtime",
            ));
        }
        let home = std::fs::canonicalize(home)
            .map_err(|error| RuntimeError::io("resolve proxy home", error))?;
        let backend = Self {
            inner,
            lease: Arc::new(Mutex::new(Some(lease))),
            process: Mutex::new(None),
            home,
            trust_file: trust_file.to_owned(),
            trust_pem: ca.trust_pem(),
        };
        backend.ensure_trust_file()?;
        Ok(backend)
    }

    fn ensure_trust_file(&self) -> Result<(), RuntimeError> {
        let metadata = std::fs::symlink_metadata(&self.trust_file)
            .map_err(|error| RuntimeError::io("inspect proxy trust", error))?;
        let actual = std::fs::canonicalize(&self.trust_file)
            .map_err(|error| RuntimeError::io("resolve proxy trust", error))?;
        if !metadata.is_file()
            || !actual.starts_with(&self.home)
            || metadata.len() > 65_536
            || !metadata.permissions().readonly()
        {
            return Err(RuntimeError::invalid(
                "proxy_trust",
                "requires a read-only public certificate inside session home",
            ));
        }
        let content =
            std::fs::read(&actual).map_err(|error| RuntimeError::io("read proxy trust", error))?;
        if content != self.trust_pem.as_bytes() {
            return Err(RuntimeError::invalid(
                "proxy_trust",
                "certificate does not match session CA",
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl ExecutionBackend for ProxyBackend {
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
        caps
    }
    fn ensure_supported(&self, spec: &LaunchSpec) -> Result<(), RuntimeError> {
        self.inner.ensure_supported(spec)?;
        if spec.home_directory != self.home
            || spec.container_image.is_some()
            || !spec.mounts.is_empty()
        {
            return Err(RuntimeError::invalid(
                "proxy_home",
                "proxy is bound to the local session home",
            ));
        }
        self.ensure_trust_file()
    }
    async fn host_identity(
        &self,
        identity: &RuntimeIdentity,
    ) -> Result<Option<HostIdentity>, RuntimeError> {
        self.inner.host_identity(identity).await
    }
    async fn spawn(&self, mut spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        self.ensure_supported(&spec)?;
        {
            let mut process = self
                .process
                .lock()
                .map_err(|_| RuntimeError::Backend("proxy process lock poisoned".into()))?;
            if process.is_some() {
                return Err(RuntimeError::Unsupported(
                    "multiple processes sharing a proxy lease",
                ));
            }
            *process = Some(RuntimeProcessId::parse("proxy-starting")?);
        }
        {
            let lease = self
                .lease
                .lock()
                .map_err(|_| RuntimeError::Backend("proxy lease lock poisoned".into()))?;
            let lease = lease
                .as_ref()
                .ok_or(RuntimeError::Unsupported("expired proxy lease"))?;
            let url = format!(
                "http://{}:{}@{}",
                lease.username(),
                lease.password(),
                lease.address()
            );
            for name in ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"] {
                spec.environment.insert_secret(name, url.clone())?;
            }
            for name in ["NO_PROXY", "no_proxy"] {
                spec.environment.insert_plain(name, "")?;
            }
            let trust = self
                .trust_file
                .to_str()
                .ok_or(RuntimeError::invalid("proxy_trust", "requires UTF-8 path"))?;
            for name in [
                "NODE_EXTRA_CA_CERTS",
                "SSL_CERT_FILE",
                "REQUESTS_CA_BUNDLE",
                "CURL_CA_BUNDLE",
            ] {
                spec.environment.insert_plain(name, trust)?;
            }
        }
        let process = match self.inner.spawn(spec).await {
            Ok(process) => process,
            Err(error) => {
                self.lease
                    .lock()
                    .map_err(|_| RuntimeError::Backend("proxy lease lock poisoned".into()))?
                    .take();
                return Err(error);
            }
        };
        *self
            .process
            .lock()
            .map_err(|_| RuntimeError::Backend("proxy process lock poisoned".into()))? =
            Some(process.id().clone());
        Ok(Arc::new(ProxyProcess {
            inner: process,
            lease: self.lease.clone(),
        }))
    }
    async fn inspect(&self, id: &RuntimeProcessId) -> Result<ProcessInspection, RuntimeError> {
        let expected = self
            .process
            .lock()
            .map_err(|_| RuntimeError::Backend("proxy process lock poisoned".into()))?
            .clone();
        if expected.as_ref() != Some(id) {
            return Err(RuntimeError::Unsupported("process outside proxy session"));
        }
        self.inner.inspect(id).await
    }
    async fn destroy(&self, id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        let expected = self
            .process
            .lock()
            .map_err(|_| RuntimeError::Backend("proxy process lock poisoned".into()))?
            .clone();
        if expected.as_ref() != Some(id) {
            return Err(RuntimeError::Unsupported("process outside proxy session"));
        }
        self.inner.destroy(id).await?;
        self.lease
            .lock()
            .map_err(|_| RuntimeError::Backend("proxy lease lock poisoned".into()))?
            .take();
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
        let expected = self
            .process
            .lock()
            .map_err(|_| RuntimeError::Backend("proxy process lock poisoned".into()))?
            .clone();
        if expected.as_ref() != Some(&spec.process_id) {
            return Err(RuntimeError::Unsupported("process outside proxy session"));
        }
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
