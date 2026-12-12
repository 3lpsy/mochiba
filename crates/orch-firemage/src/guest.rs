use orch_runtime::{EnvironmentVariables, RuntimeError};
use std::{fs, net::IpAddr, path::Path};
use url::Url;

const CA: &str = "/firemage/input/firemage/ca.pem";

pub(crate) struct Guest {
    proxy: String,
}

impl Guest {
    pub(crate) fn discover() -> Result<Self, RuntimeError> {
        let boot = fs::read_to_string("/proc/cmdline")
            .map_err(|_| RuntimeError::Unsupported("Firemage guest boot seed"))?;
        let hosts = fs::read_to_string("/etc/hosts")
            .map_err(|_| RuntimeError::Unsupported("Firemage guest gateway"))?;
        if !Path::new(CA).is_file() {
            return Err(RuntimeError::Unsupported("Firemage guest egress CA"));
        }
        let proxy = std::env::var("HTTP_PROXY")
            .map_err(|_| RuntimeError::Unsupported("Firemage guest HTTP listener"))?;
        Self::from_boot(&boot, &hosts, proxy)
    }

    pub(crate) fn from_boot(boot: &str, hosts: &str, proxy: String) -> Result<Self, RuntimeError> {
        let unavailable =
            RuntimeError::Unsupported("Firemage managed guest with a firemage-only network");
        let gateway = hosts
            .lines()
            .filter_map(|l| l.split('#').next())
            .find_map(|line| {
                let mut fields = line.split_whitespace();
                let ip = fields.next()?.parse::<IpAddr>().ok()?;
                fields
                    .any(|host| host == "gateway.firemage.internal")
                    .then_some(ip)
            });
        if !boot.split_whitespace().any(|arg| arg == "firemage.seed=1") {
            return Err(unavailable);
        }
        let url = Url::parse(&proxy)
            .map_err(|_| RuntimeError::Unsupported("Firemage guest HTTP listener"))?;
        let addr = url
            .host_str()
            .and_then(|h| h.trim_matches(['[', ']']).parse::<IpAddr>().ok());
        if gateway.is_none()
            || gateway != addr
            || url.scheme() != "http"
            || url.port().is_none_or(|p| p < 1024)
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
        {
            return Err(unavailable);
        }
        Ok(Self { proxy })
    }

    pub(crate) fn apply(&self, env: &mut EnvironmentVariables) -> Result<(), RuntimeError> {
        for key in ["http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY"] {
            env.insert_plain(key, &self.proxy)?;
        }
        for key in ["no_proxy", "NO_PROXY"] {
            env.insert_plain(key, "localhost,127.0.0.1,::1")?;
        }
        for key in [
            "SSL_CERT_FILE",
            "REQUESTS_CA_BUNDLE",
            "NODE_EXTRA_CA_CERTS",
            "CURL_CA_BUNDLE",
        ] {
            env.insert_plain(key, CA)?;
        }
        Ok(())
    }
}
