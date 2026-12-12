use super::super::super::{
    fixture,
    model::{Page, Result},
    process::Process,
};
use super::super::{collector::Collector, front::Front, model::CANARIES};
use super::{
    browser::{capabilities, ready},
    finish::close_startup,
    model::{Mode, Runtime},
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::PathBuf,
    process::Command,
};
use thirtyfour::WebDriver;

const SDK: &str = "72c8f7bb523c4c5d00273dd0817e583d53b813178c65f4afa8d524d31b2bfb81";

impl Runtime {
    pub async fn start(mode: Mode, assets: BTreeMap<String, Vec<u8>>) -> Result<Self> {
        fixture::with_free_ports(|| Self::start_once(mode, assets.clone())).await
    }

    #[allow(unsafe_code)]
    async fn start_once(mode: Mode, assets: BTreeMap<String, Vec<u8>>) -> Result<Self> {
        if unsafe { libc::geteuid() } == 0 {
            return Err("RUM runtime requires an unprivileged process".into());
        }
        if [
            "GITHUB_TOKEN",
            "FORGEJO_TOKEN",
            "ACTIONS_RUNTIME_TOKEN",
            "VAULT_TOKEN",
        ]
        .iter()
        .any(|name| std::env::var_os(name).is_some())
        {
            return Err("credential-free RUM runtime required".into());
        }
        // forge-ci's browser gate builds commit-free, so the server, bundle and journeys agree on no
        // revision there; anywhere else the binary must carry one.
        let source =
            option_env!("GATEHOUSE_SOURCE_REVISION").or(option_env!("FORGE_CI_SOURCE_REVISION"));
        if source.is_none() && std::env::var_os("FORGE_CI_BROWSER_REQUIRED").is_none() {
            return Err("source-bound RUM binary required".into());
        }
        if source.is_some_and(|value| {
            value.len() != 40
                || !value
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }) {
            return Err("malformed RUM source revision".into());
        }
        let root = fixture::repository().canonicalize()?;
        let public = root.join("dist");
        let sdk = fs::read(public.join("assets/vendor/openobserve-rum.js"))?;
        if sdk.len() > 1024 * 1024 || format!("{:x}", Sha256::digest(&sdk)) != SDK {
            return Err("pinned SDK bundle differs".into());
        }
        let directory = tempfile::Builder::new()
            .prefix("gatehouse-rum-")
            .tempdir()?;
        let path = directory.path();
        let workspace = path.join("workspace");
        fs::create_dir(&workspace)?;
        let mut collector = if matches!(mode, Mode::Trusted) {
            Some(
                Collector::start(
                    source.map(str::to_owned),
                    env!("CARGO_PKG_VERSION").to_owned(),
                )
                .await?,
            )
        } else {
            None
        };
        let [http, grpc, editor, driver_port] = fixture::ports()?;
        let mut front = Front::start(http, assets).await?;
        let mut processes = Vec::new();
        let mut phase = "server configuration";
        let staged: Result<Page> = async {
            let mut server = Command::new(env!("CARGO_BIN_EXE_gatehouse"));
            fixture::environment(&mut server, path, &File::create(path.join("server.log"))?)?;
            server.args([
                "server",
                "dev",
                "--address",
                &format!("127.0.0.1:{http}"),
                "--grpc-address",
                &format!("127.0.0.1:{grpc}"),
                "--browser-origin",
                &front.server.origin,
                "--editor-address",
                &format!("127.0.0.1:{editor}"),
                "--editor-origin",
                &format!("http://localhost:{editor}"),
            ]);
            server
                .arg("--data-dir")
                .arg(path.join("state"))
                .arg("--workspace")
                .arg(workspace)
                .arg("--public-dir")
                .arg(public)
                .arg("--remote-worker-dir")
                .arg(path.join("bootstrap"))
                .arg("--worker-endpoint")
                .arg(format!("https://localhost:{grpc}"));
            server
                .env("GATEHOUSE_DEV_USERNAME", CANARIES[0])
                .env("GATEHOUSE_DEV_PASSWORD", CANARIES[1])
                .env("GATEHOUSE_RUM_ENABLED", "true")
                .env("GATEHOUSE_RUM_ORGANIZATION", "fixture-org")
                .env("GATEHOUSE_RUM_CLIENT_TOKEN", "fixture-token")
                .env("GATEHOUSE_RUM_SITE", "")
                .env("GATEHOUSE_RUM_SERVICE", "gatehouse-webui")
                .env("GATEHOUSE_RUM_ENVIRONMENT", "test")
                .env("GATEHOUSE_RUM_SESSION_SAMPLE_RATE", "100")
                .env(
                    "GATEHOUSE_TRACING_ENABLED",
                    if matches!(mode, Mode::RustBridge) {
                        "false"
                    } else {
                        "true"
                    },
                )
                .env(
                    "GATEHOUSE_TRACING_ENDPOINT",
                    format!("{}/otlp/v1/traces", front.server.origin),
                )
                .env("GATEHOUSE_TRACING_SAMPLE_RATE", "1")
                .env("GATEHOUSE_TRACING_ENVIRONMENT", "test")
                .env("GATEHOUSE_LOG_FORMAT", "json")
                .env(
                    "GATEHOUSE_LOG",
                    "info,gatehouse_server::http::logging=debug",
                );
            if let Some(collector) = &collector {
                let config = collector.prepare(path)?;
                server
                    .env("GATEHOUSE_TRACING_ENDPOINT", config.endpoint)
                    .env("GATEHOUSE_TRACING_CA_FILE", config.ca_file)
                    .env("GATEHOUSE_TRACING_HEADERS_FILE", config.headers_file);
            }
            phase = "server spawn";
            processes.push(Process::start(&mut server)?);
            let driver = std::env::var("CHROMEDRIVER")
                .ok()
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "chromedriver".into());
            let mut driver = Command::new(driver);
            fixture::environment(&mut driver, path, &File::create(path.join("driver.log"))?)?;
            driver
                .arg(format!("--port={driver_port}"))
                .arg("--verbose")
                .env("CHROME_LOG_FILE", path.join("chrome.log"));
            processes.push(Process::start(&mut driver)?);
            let url = format!("http://127.0.0.1:{driver_port}");
            phase = "service readiness";
            ready(http, &url, &mut processes).await?;
            let output = std::env::var_os("MOCHIBA_BROWSER_OUTPUT")
                .filter(|value| !value.is_empty())
                .map_or_else(
                    || path.join("captures"),
                    |root| PathBuf::from(root).join(mode.capture_name()),
                );
            fs::create_dir_all(&output)?;
            phase = "WebDriver creation";
            let driver = WebDriver::new(&url, capabilities(&front.spki, path)?).await?;
            Ok(Page { driver, output })
        }
        .await;
        let page = match staged {
            Ok(page) => page,
            Err(error) => {
                let cleanup = close_startup(&mut front, &mut collector, processes).await;
                let logs = super::super::super::diagnostics::logs(path);
                eprintln!(
                    "RUM startup failed during {phase}:{}",
                    super::super::entry::redacted(&logs, &front.credentials().unwrap_or_default())
                );
                let error = fixture::port_conflict(error, &logs);
                return match cleanup {
                    Ok(()) => Err(error),
                    Err(cleanup) => Err(format!("{error}; RUM startup cleanup: {cleanup}").into()),
                };
            }
        };
        Ok(Self {
            page,
            front,
            collector,
            source,
            processes,
            directory: Some(directory),
        })
    }
}
