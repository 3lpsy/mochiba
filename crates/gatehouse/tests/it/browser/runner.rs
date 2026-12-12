use super::{
    fixture::Fixture,
    journeys::{self, Journey},
    model::{Browser, Page, Result},
};
use futures_util::FutureExt;
use thirtyfour::{LoggingPrefsLogLevel, prelude::*};

pub async fn run(journey: Journey) -> Result {
    let mut capabilities = DesiredCapabilities::chrome();
    if let Some(binary) = std::env::var("CHROME_BIN")
        .ok()
        .filter(|value| !value.is_empty())
    {
        capabilities.set_binary(&binary)?;
    }
    capabilities.add_arg("--headless=new")?;
    capabilities.add_arg("--no-sandbox")?;
    capabilities.add_arg("--disable-dev-shm-usage")?;
    capabilities.add_arg("--disable-gpu")?;
    capabilities.set_browser_log_level(LoggingPrefsLogLevel::All)?;
    capabilities.set_page_load_strategy(thirtyfour::PageLoadStrategy::None)?;
    let mut fixture = Fixture::start(journey).await?;
    capabilities.add_arg(&format!("--user-data-dir={}", fixture.profile().display()))?;
    let driver = match WebDriver::new(&fixture.webdriver, capabilities).await {
        Ok(driver) => driver,
        Err(error) => {
            eprintln!("WebDriver startup failed:{}", fixture.logs());
            if let Err(cleanup) = fixture.close() {
                eprintln!("browser startup cleanup: {cleanup}");
            }
            return Err(error.into());
        }
    };
    let page = Page {
        driver,
        output: fixture.output.clone(),
    };
    let mut browser = Browser { page, fixture };
    let result = std::panic::AssertUnwindSafe(journeys::run(&browser, journey))
        .catch_unwind()
        .await;
    if !matches!(&result, Ok(Ok(()))) {
        let _ = browser.screenshot("failure.png").await;
        eprintln!("{}", browser.fixture.logs());
        if let Ok(body) = browser.js("return document.body.innerText").await {
            eprintln!("browser body: {body}");
        }
        if let Ok(logs) = browser.driver.get_log("browser").await {
            for entry in logs {
                eprintln!("browser: {} {}", entry.level, entry.message);
            }
        }
    }
    let closed = browser.driver.clone().quit().await;
    let processes = browser.fixture.close();
    match result {
        Ok(Ok(())) => {
            closed?;
            processes?;
            Ok(())
        }
        Ok(Err(error)) => {
            if let Err(cleanup) = processes {
                eprintln!("browser cleanup: {cleanup}");
            }
            Err(error)
        }
        Err(panic) => {
            if let Err(cleanup) = processes {
                eprintln!("browser cleanup: {cleanup}");
            }
            std::panic::resume_unwind(panic)
        }
    }
}
