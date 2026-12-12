use crate::{NetworkError, PolicyEvaluator, Resolver};
use gatehouse_wire::{ActorId, EnsureValid, ServiceGrant, ServiceProtocol, SessionId};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::DuplexStream,
    net::TcpStream,
    sync::{Semaphore, watch},
    time::Instant,
};

pub(crate) struct InstalledGrant {
    pub(crate) grant: ServiceGrant,
    pub(crate) deadline: Instant,
    pub(crate) revoked: watch::Sender<bool>,
}

/// The controller is trusted. Session callers can only use their preinstalled destinations.
pub struct ServiceGateway {
    pub(crate) controller: ActorId,
    pub(crate) upstream_roots: Vec<reqwest::Certificate>,
    pub(crate) connections: Arc<Semaphore>,
    pub(crate) policy: Arc<PolicyEvaluator>,
    pub(crate) resolver: Arc<dyn Resolver>,
    pub(crate) grants: Mutex<BTreeMap<String, Arc<InstalledGrant>>>,
}

impl ServiceGateway {
    pub fn new(
        controller: ActorId,
        policy: PolicyEvaluator,
        resolver: Arc<dyn Resolver>,
    ) -> Result<Self, NetworkError> {
        controller
            .ensure_valid()
            .map_err(|error| NetworkError::Invalid(error.to_string()))?;
        Ok(Self {
            controller,
            upstream_roots: Vec::new(),
            connections: Arc::new(Semaphore::new(128)),
            policy: Arc::new(policy),
            resolver,
            grants: Mutex::new(BTreeMap::new()),
        })
    }

    pub(crate) fn lock_grants(&self) -> MutexGuard<'_, BTreeMap<String, Arc<InstalledGrant>>> {
        self.grants
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Operator-provided endpoint roots are separate from the interception CA.
    pub fn add_upstream_root(
        &mut self,
        controller: ActorId,
        pem: &[u8],
    ) -> Result<(), NetworkError> {
        if controller != self.controller {
            return Err(NetworkError::Denied);
        }
        if pem.len() > 65_536 || self.upstream_roots.len() >= 16 {
            return Err(NetworkError::Capacity);
        }
        self.upstream_roots
            .push(reqwest::Certificate::from_pem(pem).map_err(NetworkError::Http)?);
        Ok(())
    }

    pub fn install(
        &self,
        controller: ActorId,
        grant: ServiceGrant,
    ) -> std::future::Ready<Result<(), NetworkError>> {
        std::future::ready(self.install_sync(controller, grant))
    }

    fn install_sync(&self, controller: ActorId, grant: ServiceGrant) -> Result<(), NetworkError> {
        if controller != self.controller {
            return Err(NetworkError::Denied);
        }
        grant
            .ensure_valid()
            .map_err(|error| NetworkError::Invalid(error.to_string()))?;
        if grant.policy_id != self.policy.policy().id
            || grant.policy_revision != self.policy.policy().revision
        {
            return Err(NetworkError::Denied);
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| NetworkError::Invalid("invalid clock".into()))?
            .as_millis();
        let ttl = u128::from(grant.expires_at_unix_ms)
            .checked_sub(now)
            .filter(|ttl| *ttl > 0 && *ttl <= 86_400_000)
            .ok_or(NetworkError::Expired)?;
        let deadline = Instant::now()
            + Duration::from_millis(u64::try_from(ttl).map_err(|_| NetworkError::Expired)?);
        let mut grants = self.lock_grants();
        grants.retain(|_, entry| entry.deadline > Instant::now() && !*entry.revoked.borrow());
        if grants.len() >= 1024 {
            return Err(NetworkError::Capacity);
        }
        if let Some(existing) = grants.get(&grant.id) {
            return if existing.grant == grant {
                Ok(())
            } else {
                Err(NetworkError::Invalid("grant already exists".into()))
            };
        }
        let (revoked, _) = watch::channel(false);
        grants.insert(
            grant.id.clone(),
            Arc::new(InstalledGrant {
                grant,
                deadline,
                revoked,
            }),
        );
        Ok(())
    }

    pub fn revoke(
        &self,
        controller: ActorId,
        id: &str,
    ) -> std::future::Ready<Result<(), NetworkError>> {
        if controller != self.controller {
            return std::future::ready(Err(NetworkError::Denied));
        }
        if let Some(grant) = self.lock_grants().remove(id) {
            grant.revoked.send_replace(true);
        }
        std::future::ready(Ok(()))
    }

    /// Synchronously revokes every installed grant so session drop and shutdown tear down live streams.
    pub fn revoke_all(&self) {
        let mut grants = self.lock_grants();
        for installed in grants.values() {
            installed.revoked.send_replace(true);
        }
        grants.clear();
    }

    /// Returned streams close on expiry or revocation, including established connections.
    pub async fn connect(
        &self,
        actor: ActorId,
        session: SessionId,
        id: &str,
    ) -> Result<DuplexStream, NetworkError> {
        let installed = self
            .lock_grants()
            .get(id)
            .cloned()
            .ok_or(NetworkError::Denied)?;
        let grant = &installed.grant;
        if actor != grant.owner_id
            || session != grant.session_id
            || grant.protocol != ServiceProtocol::Tcp
        {
            return Err(NetworkError::Denied);
        }
        self.dial_installed(installed).await
    }

    /// Connects a service tunnel after verifying owner, session, pinned policy, port, and protocol.
    #[allow(clippy::too_many_arguments)]
    pub async fn connect_tunnel(
        &self,
        actor: ActorId,
        session: SessionId,
        tunnel_id: &str,
        expected_policy_id: &str,
        expected_policy_revision: u64,
        expected_port: u16,
        expected_protocol: ServiceProtocol,
    ) -> Result<DuplexStream, NetworkError> {
        let installed = self
            .lock_grants()
            .get(tunnel_id)
            .cloned()
            .ok_or(NetworkError::Denied)?;
        let grant = &installed.grant;
        if actor != grant.owner_id
            || session != grant.session_id
            || grant.policy_id != expected_policy_id
            || grant.policy_revision != expected_policy_revision
            || grant.port != expected_port
            || grant.protocol != expected_protocol
        {
            return Err(NetworkError::Denied);
        }
        self.dial_installed(installed).await
    }

    async fn dial_installed(
        &self,
        installed: Arc<InstalledGrant>,
    ) -> Result<DuplexStream, NetworkError> {
        let permit = self
            .connections
            .clone()
            .try_acquire_owned()
            .map_err(|_| NetworkError::Capacity)?;
        let grant = &installed.grant;
        let mut revoked = installed.revoked.subscribe();
        if *revoked.borrow() || Instant::now() >= installed.deadline {
            return Err(NetworkError::Expired);
        }
        let connection = async {
            let addresses = match grant.host.parse() {
                Ok(address) => vec![address],
                Err(_) => self.resolver.resolve(&grant.host).await?,
            };
            self.policy
                .ensure_allowed(&grant.host, &addresses, grant.port, grant.protocol)?;
            let mut last = None;
            for address in addresses {
                match TcpStream::connect((address, grant.port)).await {
                    Ok(stream) => return Ok(stream),
                    Err(error) => last = Some(error),
                }
            }
            Err(last.map_or(NetworkError::Denied, NetworkError::Io))
        };
        let mut upstream = tokio::select! {
            result = tokio::time::timeout(Duration::from_secs(10), connection) => result.map_err(|_| NetworkError::Timeout)??,
            _ = revoked.changed() => return Err(NetworkError::Expired),
            () = tokio::time::sleep_until(installed.deadline) => return Err(NetworkError::Expired),
        };
        let (client, mut pump) = tokio::io::duplex(64 * 1024);
        tokio::spawn(async move {
            let _permit = permit;
            tokio::select! {
                _ = tokio::io::copy_bidirectional(&mut pump, &mut upstream) => {},
                _ = revoked.changed() => {},
                () = tokio::time::sleep_until(installed.deadline) => {},
            }
        });
        Ok(client)
    }
}
