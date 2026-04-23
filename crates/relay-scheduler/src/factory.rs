use crate::driver::{RealCommandRunner, SchedulerDriver};
use anyhow::Result;

pub fn default_driver() -> Result<Box<dyn SchedulerDriver>> {
    #[cfg(target_os = "linux")]
    {
        Ok(Box::new(crate::cron_driver::CronDriver::new(
            RealCommandRunner,
        )))
    }
    #[cfg(target_os = "macos")]
    {
        anyhow::bail!("macOS driver not yet implemented");
    }
    #[cfg(target_os = "windows")]
    {
        anyhow::bail!("Windows driver not yet implemented");
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        anyhow::bail!("unsupported platform");
    }
}
