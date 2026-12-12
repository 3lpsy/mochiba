use crate::NetworkError;
use async_trait::async_trait;
use std::net::IpAddr;

#[async_trait]
pub trait Resolver: Send + Sync {
    async fn resolve(&self, hostname: &str) -> Result<Vec<IpAddr>, NetworkError>;
}

/// Uses the operator's resolver. Packet controls must block alternate DNS from sandboxes.
pub struct SystemResolver;
#[async_trait]
impl Resolver for SystemResolver {
    async fn resolve(&self, hostname: &str) -> Result<Vec<IpAddr>, NetworkError> {
        Ok(tokio::net::lookup_host((hostname, 0))
            .await?
            .map(|address| address.ip())
            .take(65)
            .collect())
    }
}
