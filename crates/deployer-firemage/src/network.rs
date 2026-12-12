use crate::{FiremageConfig, client::Api};
use deployer::DeployError;
use serde::Deserialize;
use std::net::IpAddr;
use url::{Host, Url};
use uuid::Uuid;

pub(crate) struct GuestRoute {
    pub endpoint: Url,
    pub address: IpAddr,
}

#[derive(Deserialize)]
struct Network {
    id: Uuid,
    gateway: Option<IpAddr>,
    gateway6: Option<IpAddr>,
    policy: Mode,
}

#[derive(Deserialize)]
struct Mode {
    mode: String,
}

#[derive(Deserialize)]
struct Catalog {
    id: Uuid,
    owner_id: Uuid,
    policy: Policy,
}

#[derive(Deserialize)]
struct Policy {
    http: Option<Http>,
    #[serde(default)]
    socks: Vec<Rule>,
    #[serde(default)]
    tunnels: Vec<Tunnel>,
}

#[derive(Deserialize)]
struct Http {
    rules: Vec<Rule>,
}

#[derive(Deserialize)]
struct Rule {
    action: Option<String>,
    connection: Option<Connection>,
}

#[derive(Deserialize)]
struct Connection {
    route: Route,
}

#[derive(Deserialize)]
struct Route {
    mode: String,
    proxy: Option<Uuid>,
}

impl Connection {
    fn is_via(&self, proxy: Uuid) -> bool {
        self.route.mode == "proxy" && self.route.proxy == Some(proxy)
    }
}

#[derive(Deserialize)]
struct Tunnel {
    name: String,
    listen_port: u16,
    target_host: Option<String>,
    target_port: Option<u16>,
    connection: Option<Connection>,
}

impl Api {
    pub(crate) async fn guest_route(
        &self,
        cfg: &FiremageConfig,
        endpoint: &str,
    ) -> Result<GuestRoute, DeployError> {
        let network: Network = self.get(&format!("v1/networks/{}", cfg.network_id)).await?;
        if network.id != cfg.network_id || network.policy.mode != "firemage-only" {
            return Err(DeployError::Invalid);
        }
        let address = network
            .gateway
            .or(network.gateway6)
            .ok_or(DeployError::Invalid)?;
        let catalog: Catalog = self
            .get(&format!("v1/egress/policies/{}", cfg.egress_policy_id))
            .await?;
        if catalog.id != cfg.egress_policy_id || catalog.owner_id != cfg.owner_id {
            return Err(DeployError::Conflict);
        }
        let endpoint = catalog
            .policy
            .control_endpoint(endpoint, cfg.upstream_proxy_id)?;
        Ok(GuestRoute { endpoint, address })
    }
}

impl Policy {
    fn control_endpoint(&self, endpoint: &str, proxy: Uuid) -> Result<Url, DeployError> {
        let mut endpoint = Url::parse(endpoint).map_err(|_| DeployError::Invalid)?;
        let Some(Host::Domain(host)) = endpoint.host() else {
            return Err(DeployError::Invalid);
        };
        if endpoint.scheme() != "https"
            || endpoint.path() != "/"
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        {
            return Err(DeployError::Invalid);
        }
        let rules = self
            .http
            .iter()
            .flat_map(|http| &http.rules)
            .chain(&self.socks);
        for rule in rules {
            if rule.action.as_deref() != Some("deny")
                && (!matches!(rule.action.as_deref(), None | Some("allow"))
                    || !rule.connection.as_ref().is_some_and(|c| c.is_via(proxy)))
            {
                return Err(DeployError::Invalid);
            }
        }
        if self.tunnels.iter().any(|t| {
            t.target_host.is_none() || !t.connection.as_ref().is_some_and(|c| c.is_via(proxy))
        }) {
            return Err(DeployError::Invalid);
        }
        let t = self
            .tunnels
            .iter()
            .find(|t| {
                t.name == "mochiba-control"
                    && t.target_host.as_deref() == Some(host)
                    && t.target_port == endpoint.port_or_known_default()
            })
            .ok_or(DeployError::Invalid)?;
        if t.listen_port < 1024 {
            return Err(DeployError::Invalid);
        }
        endpoint
            .set_port(Some(t.listen_port))
            .map_err(|()| DeployError::Invalid)?;
        Ok(endpoint)
    }
}
