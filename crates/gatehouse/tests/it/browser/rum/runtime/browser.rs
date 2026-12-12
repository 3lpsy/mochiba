use super::super::super::{model::Result, process::Process};
use std::{path::Path, time::Duration};
use thirtyfour::{DesiredCapabilities, prelude::*};

pub(super) fn capabilities(spki: &str, root: &Path) -> Result<thirtyfour::ChromeCapabilities> {
    let mut capabilities = DesiredCapabilities::chrome();
    if let Some(binary) = std::env::var("CHROME_BIN")
        .ok()
        .filter(|value| !value.is_empty())
    {
        capabilities.set_binary(&binary)?;
    }
    for argument in [
        "--headless=new",
        "--no-sandbox",
        "--disable-dev-shm-usage",
        "--disable-gpu",
        "--window-size=1440,1000",
        "--no-proxy-server",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-sync",
        "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1",
    ] {
        capabilities.add_arg(argument)?;
    }
    capabilities.add_arg(&format!("--ignore-certificate-errors-spki-list={spki}"))?;
    capabilities.add_arg(&format!(
        "--user-data-dir={}",
        root.join("chrome-profile").display()
    ))?;
    Ok(capabilities)
}
pub(super) async fn ready(http: u16, driver: &str, processes: &mut [Process]) -> Result {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(1))
        .build()?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        for (index, process) in processes.iter_mut().enumerate() {
            process.ensure_running(["RUM server", "RUM driver"][index])?;
        }
        if client
            .get(format!("http://127.0.0.1:{http}/health"))
            .send()
            .await
            .is_ok_and(|r| r.status() == 200)
            && client
                .get(format!("{driver}/status"))
                .send()
                .await
                .is_ok_and(|r| r.status() == 200)
        {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("RUM server or browser driver did not become ready".into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
