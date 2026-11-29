#[cfg(target_os = "linux")]
use crate::driver::RealCommandRunner;
use crate::driver::SchedulerDriver;
use anyhow::Result;

pub fn default_driver() -> Result<Box<dyn SchedulerDriver>> {
    #[cfg(target_os = "linux")]
    {
        let cfg = directories::ProjectDirs::from("", "", "")
            .map(|p| p.config_dir().to_path_buf())
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from))
            .or_else(|| {
                std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config"))
            })
            .ok_or_else(|| anyhow::anyhow!("cannot resolve config dir"))?;
        let unit_dir = cfg.join("systemd").join("user");
        Ok(Box::new(crate::systemd_driver::SystemdDriver::new(
            RealCommandRunner,
            unit_dir,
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
