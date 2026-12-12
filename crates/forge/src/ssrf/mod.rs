mod policy;
#[cfg(test)]
mod tests;

pub use gatehouse_wire::{is_private_domain, is_public_ip};
pub use policy::{
    OutboundHttpPolicy, build_pinned_client, resolve_and_validate_addrs, validate_https_url,
};
