use super::super::super::{model::Result, process::Process};
use super::{
    super::{collector::Collector, front::Front},
    model::Runtime,
};
use std::fs;

pub(super) async fn stop_processes(mut processes: Vec<Process>) -> Result {
    tokio::task::spawn_blocking(move || {
        let mut errors = Vec::new();
        for (index, process) in processes.iter_mut().enumerate().rev() {
            let stopped = if index == 0 {
                process.stop_gracefully()
            } else {
                process.stop()
            };
            if let Err(error) = stopped {
                errors.push(error.to_string());
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; ").into())
        }
    })
    .await?
}
impl Runtime {
    pub async fn stop_services(&mut self) -> Result {
        let mut errors = Vec::new();
        if self.page.driver.clone().quit().await.is_err() {
            errors.push("RUM browser did not close".to_owned());
        }
        if let Err(error) = stop_processes(std::mem::take(&mut self.processes)).await {
            errors.push(error.to_string());
        }
        if let Err(error) = self.front.close().await {
            errors.push(error.to_string());
        }
        if let Some(collector) = &mut self.collector
            && let Err(error) = collector.close().await
        {
            errors.push(error.to_string());
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; ").into())
        }
    }
    pub fn backend_log(&self) -> Result<Vec<u8>> {
        let path = self.root()?.join("server.log");
        let size = fs::metadata(&path)?.len();
        if size > 2 * 1024 * 1024 {
            return Err("RUM server output exceeds bound".into());
        }
        let raw = fs::read(path)?;
        if u64::try_from(raw.len())? != size {
            return Err("RUM server output changed after shutdown".into());
        }
        Ok(raw)
    }
    pub fn remove_scratch(&mut self) -> Result {
        self.directory
            .take()
            .ok_or("RUM scratch already removed")?
            .close()?;
        Ok(())
    }
}

pub(super) async fn close_startup(
    front: &mut Front,
    collector: &mut Option<Collector>,
    processes: Vec<Process>,
) -> Result {
    let mut errors = Vec::new();
    if let Err(error) = stop_processes(processes).await {
        errors.push(error.to_string());
    }
    if let Err(error) = front.close().await {
        errors.push(error.to_string());
    }
    if let Some(collector) = collector
        && let Err(error) = collector.close().await
    {
        errors.push(error.to_string());
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; ").into())
    }
}
