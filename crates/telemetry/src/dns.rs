use std::{io, net::ToSocketAddrs, sync::Arc};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use tokio::sync::Semaphore;

#[derive(Debug)]
pub(crate) struct Resolver(Arc<Semaphore>);

impl Default for Resolver {
    fn default() -> Self {
        Self(Arc::new(Semaphore::new(1)))
    }
}

impl Resolver {
    fn lookup(&self, lookup: impl FnOnce() -> io::Result<Addrs> + Send + 'static) -> Resolving {
        let capacity = self.0.clone();
        Box::pin(async move {
            let permit = capacity.acquire_owned().await?;
            tokio::task::spawn_blocking(move || {
                // Cancellation must not free capacity while an OS resolver is still running.
                let _permit = permit;
                lookup()
            })
            .await?
            .map_err(Into::into)
        })
    }
}

impl Resolve for Resolver {
    fn resolve(&self, name: Name) -> Resolving {
        self.lookup(move || {
            (name.as_str(), 0)
                .to_socket_addrs()
                .map(|addresses| Box::new(addresses) as Addrs)
        })
    }
}

#[cfg(test)]
#[path = "tests/dns.rs"]
mod tests;
