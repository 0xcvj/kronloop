use crate::driver::{RealCommandRunner, SchedulerDriver};
use anyhow::{bail, Result};

pub fn default_driver() -> Result<Box<dyn SchedulerDriver>> {
    #[cfg(target_os = "linux")]
    {
        return Ok(Box::new(crate::cron_driver::CronDriver::new(RealCommandRunner)));
    }
    #[cfg(target_os = "macos")]
    {
        bail!("macOS driver not yet implemented");
    }
    #[cfg(target_os = "windows")]
    {
        bail!("Windows driver not yet implemented");
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        bail!("unsupported platform");
    }
}
