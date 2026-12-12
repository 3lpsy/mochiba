use super::CertificateAuthority;
use crate::NetworkError;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_rustls::rustls::ServerConfig;

const MAX_CACHED_CERTS: usize = 128;
const CERT_REUSE_TTL: Duration = Duration::from_mins(50);

struct CachedLeaf {
    host: String,
    config: Arc<ServerConfig>,
    expires_at: Instant,
}

/// Bounded LRU cache for per-host ephemeral leaf certificates (50m reuse / 1h cert lifetime).
pub(super) struct LeafCertCache {
    ca: Arc<CertificateAuthority>,
    entries: Mutex<VecDeque<CachedLeaf>>,
}

impl LeafCertCache {
    pub(super) fn new(ca: Arc<CertificateAuthority>) -> Self {
        Self {
            ca,
            entries: Mutex::new(VecDeque::new()),
        }
    }

    pub(super) fn get_or_mint(&self, host: &str) -> Result<Arc<ServerConfig>, NetworkError> {
        let now = Instant::now();
        {
            let mut entries = self
                .entries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            entries.retain(|entry| entry.expires_at > now);
            if let Some(position) = entries.iter().position(|entry| entry.host == host)
                && let Some(entry) = entries.remove(position)
            {
                let config = Arc::clone(&entry.config);
                entries.push_back(entry);
                return Ok(config);
            }
        }
        let config = self.ca.server_config(host)?;
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        entries.retain(|entry| entry.expires_at > now && entry.host != host);
        while entries.len() >= MAX_CACHED_CERTS {
            entries.pop_front();
        }
        entries.push_back(CachedLeaf {
            host: host.to_owned(),
            config: Arc::clone(&config),
            expires_at: now + CERT_REUSE_TTL,
        });
        Ok(config)
    }
}
