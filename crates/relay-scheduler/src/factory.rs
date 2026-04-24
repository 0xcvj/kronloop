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
        let home = directories::UserDirs::new().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
        let dir = home.home_dir().join("Library/LaunchAgents");
        return Ok(Box::new(crate::launchd_driver::LaunchdDriver::new(
            crate::RealCommandRunner,
            dir,
        )));
    }
    #[cfg(target_os = "windows")]
    {
        return Ok(Box::new(
            crate::task_scheduler_driver::TaskSchedulerDriver::new(crate::RealCommandRunner),
        ));
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        anyhow::bail!("unsupported platform");
    }
}
