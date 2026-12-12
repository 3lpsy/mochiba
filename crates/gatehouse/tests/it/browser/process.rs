use super::model::Result;
use std::os::unix::process::CommandExt;
use std::{
    process::{Child, Command},
    time::{Duration, Instant},
};

pub struct Process {
    child: Child,
    stopped: bool,
}

impl Process {
    #[allow(unsafe_code)]
    pub fn start(command: &mut Command) -> Result<Self> {
        command.process_group(0);
        unsafe {
            command.pre_exec(|| {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(Self {
            child: command.spawn()?,
            stopped: false,
        })
    }

    pub fn ensure_running(&mut self, name: &str) -> Result {
        if let Some(status) = self.child.try_wait()? {
            return Err(format!("{name} stopped before browser readiness: {status}").into());
        }
        Ok(())
    }

    pub fn stop(&mut self) -> Result {
        self.stop_mode(false)
    }

    pub fn stop_gracefully(&mut self) -> Result {
        self.stop_mode(true)
    }

    #[allow(unsafe_code)]
    fn stop_mode(&mut self, strict: bool) -> Result {
        if self.stopped {
            return Ok(());
        }
        let group = i32::try_from(self.child.id())?;
        unsafe {
            libc::kill(-group, libc::SIGINT);
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut natural = false;
        loop {
            if self.child.try_wait()?.is_some() {
                natural = true;
                break;
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        unsafe {
            libc::kill(-group, libc::SIGKILL);
        }
        let _ = self.child.kill();
        let status = self.child.wait()?;
        self.stopped = true;
        if strict && (!natural || !status.success()) {
            return Err(format!("owned browser server did not stop gracefully: {status}").into());
        }
        Ok(())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            eprintln!("browser fixture process cleanup: {error}");
        }
    }
}
